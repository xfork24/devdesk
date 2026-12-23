# 15 分钟快速上手：从零构建并运行第一个领域包

本教程带你用独立的 **DevDesk 0.6.0 领域 SDK** 在空白目录中完成两轮迭代：

1. **阶段 A（`0.1.0`）**：生成 `onboard-demo` 骨架 → 校验并构建 ZIP → 本地直测 Worker → 在本地 `devdesk-host` 上准备 Worker 镜像、导入、激活并通过 RPC 调用处理器。
2. **阶段 B（`0.1.1`）**：为同一个包加入声明式贡献、React 页面、TypeScript、ESLint 边界检查与 Vite 生产构建 → 打包升级并激活，在浏览器中完成交互调用。

> 全程使用独立临时数据目录，不需要大模型凭据、GitHub 账号或源码仓库。如需从源码仓库生成 SDK 与 Web Core 制品，可参考 [`scripts/release/package.sh`](../../scripts/release/package.sh) 与 [领域工作台独立发行](../design/run-binary.md#领域工作台独立发行)。

---

## 第一步：解压 SDK 并准备 Python 校验环境

新建一个干净的工作目录（例如 `~/devdesk-plugin-lab`），解压 `devdesk-domain-sdk-0.6.0.tar.gz`，并创建安装了 `jsonschema==4.26.0` 的 Python 虚拟环境。后续所有**构建终端**命令均在此工作目录执行：

```bash
mkdir -p ~/devdesk-plugin-lab && cd ~/devdesk-plugin-lab
mkdir -p sdk/domain plugins

# 将路径替换为实际的 SDK 压缩包位置
tar -xzf /path/to/devdesk-domain-sdk-0.6.0.tar.gz \
  -C sdk/domain --strip-components 1
export DEVDESK_SDK="$PWD/sdk/domain"

# 创建校验专用 Python 虚拟环境
python3 -m venv .venv
. .venv/bin/activate
python3 -m pip install 'jsonschema==4.26.0'
export DEVDESK_PYTHON="$PWD/.venv/bin/python"

# 定义便捷函数调用 CLI
domain_cli() { node "$DEVDESK_SDK/cli/devdesk-domain.mjs" "$@"; }
```

> `devdesk-domain` 通过环境变量 `DEVDESK_PYTHON`（未设置时回退到 `python3`）执行 Schema 校验。请始终使用 `"$DEVDESK_PYTHON"` 或 `python3`，避免部分系统缺少裸 `python` 命令。

---

## 第二步：初始化 `onboard-demo`、静态检查与打包

```bash
export DEMO_DOMAIN="$PWD/plugins/onboard-demo"

domain_cli init onboard-demo "$DEMO_DOMAIN" --layout v2
domain_cli check "$DEMO_DOMAIN"
"$DEMO_DOMAIN/build.sh"
```

本教程用 `--layout v2` 生成带示例处理器的单文件骨架。`init` 默认生成的包结构 v3 不含示例服务，正式的新包请用默认结构并通过 `add-service` 添加服务，见[包结构 v3](../sdk/cli-and-packaging.md#20-包结构-v3基础模板与托管文件)。

在新建的示例目录下，输出文件为 `dist/onboard-demo-0.1.0.zip`。`init` 会生成以下文件。

- `domain.json`：声明包 ID `onboard-demo`、版本 `0.1.0`、入口 `runtime/worker.mjs` 以及处理器 `onboard-demo.ping`（接收空对象 `{}`，返回 `{"pong": "onboard-demo.ping"}`）。
- `runtime/worker.mjs`：纯 ES 模块，只导出 `handlers` 表。
- `tests/handlers.test.mjs` 用于检查处理器。`build.sh`、`BUILD.md` 和 `.gitignore` 供源码构建使用。

`check` 校验包格式（`format: 2`）、协议（`domain_protocol: 3`）、JSON Schema、工具与样式规则；`build` 会重新执行检查并生成 ZIP，自动写入 `manifest.json`、逐文件 SHA-256 摘要以及从引用推导出的 `requires.handlers`。CLI 实现详见 [`sdk/domain/cli/devdesk-domain.mjs`](../../sdk/domain/cli/devdesk-domain.mjs)。

### 不依赖 Docker 的本地处理器冒烟

在连接 Host 前，可直接用 SDK 内置的同一份引导模块 `worker/bootstrap.mjs` 验证入口导出、握手和单次调用：

```bash
# 1) 验证 describe 握手
printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"describe","params":{}}' |
  node "$DEVDESK_SDK/worker/bootstrap.mjs" "$DEMO_DOMAIN/runtime/worker.mjs"

# 2) 验证 invoke 调用
printf '%s\n' '{"jsonrpc":"2.0","id":2,"method":"invoke","params":{"handler":"onboard-demo.ping","input":{}}}' |
  node "$DEVDESK_SDK/worker/bootstrap.mjs" "$DEMO_DOMAIN/runtime/worker.mjs"
```

预期分别输出：
- `{"jsonrpc":"2.0","id":1,"result":{"api":2,"handlers":["onboard-demo.ping"]}}`
- `{"jsonrpc":"2.0","id":2,"result":{"pong":"onboard-demo.ping"}}`

---

## 第三步：启动本地 Host 并准备 Docker Worker 镜像

**新开一个终端（Host 终端）**，使用独立数据目录启动 `devdesk-host`（将二进制与 Web Core 路径替换为实际解压路径）：

```bash
cd ~/devdesk-plugin-lab
/path/to/devdesk-host \
  --data "$PWD/dev-data" \
  --web-dir /path/to/devdesk-core-web-0.6.0 \
  --port 4317
```

Host 启动时会打印「本机连接密钥文件」的路径，默认是 `~/.devdesk-host-auth/<端口>.token`。浏览器和脚本都用其中的密钥建立会话，不要把内容写进日志或提交到仓库。

其中 `dev-data` 是数据父目录：Core 数据放在 `dev-data/core`，激活 `onboard-demo` 后，它的项目数据自动归入 `dev-data/onboard-demo`。

**回到构建终端**，先用 `verify` 核对目标 Host 是否具备本包声明的能力，再读取 Host 要求的固定 Worker 镜像摘要并预拉取镜像：

```bash
export DEMO_HOST_URL="http://127.0.0.1:4317"
domain_cli verify "$DEMO_DOMAIN" --url "$DEMO_HOST_URL"

# 本机连接密钥文件，路径以 Host 启动时打印的为准
export DEMO_TOKEN_FILE="$HOME/.devdesk-host-auth/4317.token"

cookie_file="$(mktemp)"
"$DEVDESK_PYTHON" -c 'import json, sys; print(json.dumps({"access_token": open(sys.argv[1]).read().strip()}))' \
  "$DEMO_TOKEN_FILE" |
  curl -fsS -c "$cookie_file" -H 'Content-Type: application/json' \
    -d @- "$DEMO_HOST_URL/session" >/dev/null
worker_image="$(curl -fsS -b "$cookie_file" "$DEMO_HOST_URL/capabilities" |
  "$DEVDESK_PYTHON" -c 'import json, sys; print(json.load(sys.stdin)["worker"]["image"])')"
rm -f "$cookie_file"

# 关键：GET /capabilities 返回的是裸 digest（sha256:...），必须带上 node@ 前缀拉取！
docker image inspect "node@$worker_image" >/dev/null 2>&1 || docker pull "node@$worker_image"
```

> **重要避坑（Docker 镜像拉取格式）**：`GET /capabilities` 返回的 `worker.image` 是不含仓库名的裸摘要（例如 `sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f`）。直接执行 `docker pull "$worker_image"` 会报 `invalid reference format`。必须执行 `docker pull "node@$worker_image"`；Host 以 `node@<摘要>` 和 `--pull=never` 启动沙箱容器，不会代为拉取。
>
> `verify` 连接本机回环地址时会自动读取默认的密钥文件，路径不同时设置 `DEVDESK_VERIFY_BOOTSTRAP_FILE`。目标是远程 Host 时设置 `DEVDESK_VERIFY_ACCESS_TOKEN`。详见 [远程连接](../design/run-binary.md#远程连接)。

---

## 第四步：导入、激活并通过 RPC 验证 `0.1.0`

1. 在浏览器打开 `http://127.0.0.1:4317`，在「连接密钥」中填入密钥文件的内容，点击**「验证并连接」**。
2. 在左侧进入**「领域管理」**，选择 `onboard-demo-0.1.0.zip`，点击**「审阅权限」**，核对后点击**「确认安装」**。
3. 在「已安装的领域包」列表中找到 `onboard-demo 0.1.0`，点击**「激活」**。

`0.1.0` 还没有 Web 页面，回到**构建终端**执行下面的 Node 脚本，端到端验证会话认证、活动代次 `epoch`、Docker Worker 沙箱与 Schema 校验：

```bash
node --input-type=module <<'JS'
import { readFileSync } from "node:fs";

const base = process.env.DEMO_HOST_URL;
const access_token = readFileSync(process.env.DEMO_TOKEN_FILE, "utf8").trim();
const session = await fetch(new URL("/session", base), {
  method: "POST",
  headers: { "content-type": "application/json" },
  body: JSON.stringify({ access_token }),
});
if (!session.ok) throw new Error(`Session failed: ${session.status}`);
const cookie = session.headers.get("set-cookie").split(";", 1)[0];

async function rpc(method, params = {}) {
  const response = await fetch(new URL("/rpc", base), {
    method: "POST",
    headers: { "content-type": "application/json", cookie },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  if (!response.ok) throw new Error(`HTTP ${response.status}`);
  const reply = await response.json();
  if (reply.error) throw new Error(JSON.stringify(reply.error));
  return reply.result;
}

const { active, epoch } = await rpc("query.domain.active");
if (active?.id !== "onboard-demo") {
  throw new Error("请先在领域管理中激活 onboard-demo");
}
const reply = await rpc("query.domain.invoke", {
  epoch,
  handler: "onboard-demo.ping",
  input: {},
});
if (reply.pong !== "onboard-demo.ping") {
  throw new Error(JSON.stringify(reply));
}
console.log("RPC 调用成功：", reply);
JS
```

终端输出 `RPC 调用成功： { pong: 'onboard-demo.ping' }` 即表示内核、Docker 沙箱、入口握手与处理器调用链路全部通畅。更多 RPC 细节见 [领域包接口](../design/reference/rpc.md#领域包接口)。

---

## 第五步：升级至 `0.1.1`，为同一个包加上第一个 Web 页面

现在保留已有处理器，把版本升到 `0.1.1`（Host 允许同一 ID 与版本的不同构建并存，仅以构建摘要区分，因此每次升级都应递增版本号），并添加最小 Web 界面、类型检查、ESLint 边界检查与样式表。

### 1. 更新 `$DEMO_DOMAIN/domain.json`

在顶层把 `version` 改为 `"0.1.1"`，加入 `exclude` 与 `ui` 字段。由于本例仅使用 `@devdesk/web-sdk`（未使用 `@devdesk/web-kit`），目标中的 `"kit"` 字段可省略；若后续引入 Kit 组件（如 `RoleConversation`、`ConfigurationPage`），再加上 `"kit": "0.6"`。

```json
{
  "id": "onboard-demo",
  "version": "0.1.1",
  "exclude": ["web"],
  "runtime": {
    "entry": "runtime/worker.mjs",
    "handlers": {
      "onboard-demo.ping": {
        "input_schema": { "type": "object", "additionalProperties": false },
        "output_schema": {
          "type": "object",
          "required": ["pong"],
          "additionalProperties": false,
          "properties": { "pong": { "const": "onboard-demo.ping" } }
        }
      }
    }
  },
  "ui": {
    "contributions": "ui/contributions.json",
    "style_prefix": "od-",
    "targets": [
      {
        "renderer": "web.react",
        "sdk": 1,
        "styles": ["ui/web/demo.css"],
        "bindings": [
          {
            "contribution": "onboard-demo.home",
            "entry": "ui/web/workbench.mjs",
            "export": "Home",
            "home": true
          }
        ]
      }
    ]
  }
}
```

### 2. 创建贡献清单与带前缀的样式表

**`$DEMO_DOMAIN/ui/contributions.json`**（声明与渲染器无关的页面元数据）：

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

**`$DEMO_DOMAIN/ui/web/demo.css`**（所有选择器必须带有清单声明的 `od-` 前缀）：

```css
.od-main {
  display: grid;
  gap: 1rem;
  max-width: 42rem;
}

.od-status {
  font-family: ui-monospace, SFMono-Regular, monospace;
}
```

### 3. 创建 Web 源码与工程配置

**`$DEMO_DOMAIN/web/entry.tsx`**（入口文件只导出 React 组件，满足 W1 契约）：

```tsx
import { useState } from "react";
import { ActionButton, DomainLayout, useDomain } from "@devdesk/web-sdk";

export function Home() {
  const { invoke } = useDomain();
  const [message, setMessage] = useState("");
  const [busy, setBusy] = useState(false);

  async function runPing() {
    setBusy(true);
    try {
      const reply = await invoke("onboard-demo.ping", {});
      setMessage(JSON.stringify(reply));
    } catch (error) {
      setMessage(String(error));
    } finally {
      setBusy(false);
    }
  }

  return (
    <DomainLayout navigation={null}>
      <main className="od-main">
        <h1>Onboard Demo</h1>
        <ActionButton type="button" disabled={busy} onClick={() => void runPing()}>
          调用处理器
        </ActionButton>
        {message && (
          <p className="od-status" role="status">
            {message}
          </p>
        )}
      </main>
    </DomainLayout>
  );
}
```

**`$DEMO_DOMAIN/web/vite.config.mjs`**（输出到独立的 `dist/` 目录，避免 `emptyOutDir: true` 清空手写的 `ui/web/demo.css`）：

```js
import { resolve } from "node:path";

const sdkDir =
  process.env.DEVDESK_SDK ?? resolve(import.meta.dirname, "../../../sdk/domain");
const { createDomainConfig } = await import(resolve(sdkDir, "vite.mjs"));

export default createDomainConfig({
  entry: resolve(import.meta.dirname, "entry.tsx"),
  outDir: resolve(import.meta.dirname, "dist"),
});
```

**`$DEMO_DOMAIN/web/tsconfig.json`**（继承 SDK 的 `tsconfig.web.json` 并映射 Web SDK / Kit 声明文件）：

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
    },
    "typeRoots": ["./node_modules/@types"]
  },
  "include": ["entry.tsx"]
}
```

**`$DEMO_DOMAIN/web/eslint.config.js`**（启用 SDK 边界检查，禁止直接调用 `fetch` / `EventSource` / `location` / `history`）：

```js
import { resolve } from "node:path";

const sdkDir =
  process.env.DEVDESK_SDK ?? resolve(import.meta.dirname, "../../../sdk/domain");
const { createDomainEslintConfig } = await import(resolve(sdkDir, "eslint.mjs"));

export default await createDomainEslintConfig({
  packageDir: import.meta.dirname,
  entry: "entry.tsx",
});
```

### 4. 安装前端依赖、执行检查、构建并用 `--asset` 打包

```bash
(
  cd "$DEMO_DOMAIN/web"
  npm init -y
  npm pkg set type=module \
    scripts.build="vite build" \
    scripts.lint="eslint --config eslint.config.js . --max-warnings 0" \
    scripts.typecheck="tsc --noEmit -p tsconfig.json"
  npm install 'react@^19' 'react-dom@^19'
  npm install -D \
    'vite@^7' 'typescript@~5.9' '@types/react@^19' '@types/react-dom@^19' \
    'eslint@^10' '@eslint/js@^10' 'globals@^17' \
    'typescript-eslint@^8' 'eslint-plugin-react-hooks@^7' \
    'eslint-plugin-react-refresh@^0.5' 'eslint-config-prettier@^10'
  npm run lint
  npm run typecheck
  npm run build
)

# 通过 --asset 将 Vite 输出的 dist/ 合并到包内 ui/web/，同时保留源码中的 ui/web/demo.css
domain_cli check "$DEMO_DOMAIN" --asset "$DEMO_DOMAIN/web/dist:ui/web"
domain_cli build "$DEMO_DOMAIN" \
  --asset "$DEMO_DOMAIN/web/dist:ui/web" \
  --out "$PWD/onboard-demo-0.1.1.zip"
```

> `verify <目录>` 不接受 `--asset`，对页面放在 `web/dist` 的包会报告首页模块不存在。本次没有新增 `requires`，沿用第三步对 `0.1.0` 的核对结果即可。

### 5. 导入并激活 `0.1.1`

回到浏览器中的**「领域管理」**，按同样步骤审阅并安装 `onboard-demo-0.1.1.zip`，然后点击 `0.1.1` 行上的**「激活」**。

激活后进入 SDK 自动装配的**「业务总览」**，`home: true` 绑定的页面是其中名为 **Onboard Demo** 的业务。点击**「进入业务」**打开页面，再点击**「调用处理器」**，页面应显示 `{"pong":"onboard-demo.ping"}`。

> 为什么把 Vite 输出写到 `web/dist` 再用 `--asset "$DEMO_DOMAIN/web/dist:ui/web"` 装包？因为 [`sdk/domain/vite.mjs`](../../sdk/domain/vite.mjs) 默认开启 `emptyOutDir: true`，直接输出到 `ui/web` 会把你手写的 `ui/web/demo.css` 清空。用独立构建目录 + `--asset` 既干净又安全，也是两个内置插件的标准做法。

---

## 下一步

你已经跑通了「处理器 + Web 页面 + CLI 检查与打包 + Host 激活」的完整闭环。接下来进入真实业务设计：

- 前往 **[业务建模与配置目录](./modeling-and-catalog.md)**，为你的领域建立业务对象类型、关系、配置目录与多步骤工作流。
- 或查看 [CLI 与打包参考](../sdk/cli-and-packaging.md) 与 [Web 工具链参考](../sdk/web-tooling.md)。
