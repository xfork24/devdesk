# 快速上手：从空目录到本地试装

本教程新建领域包 `onboard-demo`，声明一个公开服务，写处理器、测试、签名构建、预检，再装进本机开发 Host 调用一次。最后说明怎样把同一个包交给集群。

过程中不需要模型密钥、GitHub 账号或 DevDesk 源码。需要准备：

- Node.js 24 或更高版本、Python 3.12 或更高版本、Docker。
- DevDesk 0.6.0 的三份发行制品：`devdesk-domain-sdk-0.6.0.tar.gz`、`devdesk-host`、`devdesk-core-web-0.6.0`。在源码仓库里可用 [`scripts/release/package.sh`](../../scripts/release/package.sh) 生成。

## 1. 准备 SDK

```bash
mkdir -p ~/devdesk-lab/sdk/domain && cd ~/devdesk-lab
tar -xzf /path/to/devdesk-domain-sdk-0.6.0.tar.gz -C sdk/domain --strip-components 1
export DEVDESK_SDK="$PWD/sdk/domain"

python3 -m venv .venv
.venv/bin/python -m pip install 'jsonschema==4.26.0'
export DEVDESK_PYTHON="$PWD/.venv/bin/python"

domain_cli() { node "$DEVDESK_SDK/cli/devdesk-domain.mjs" "$@"; }
```

CLI 用 `DEVDESK_PYTHON` 执行 Schema 校验，没有设置时使用 `python3`。在 DevDesk 源码仓库里开发时，把 `DEVDESK_SDK` 指向仓库的 `sdk/domain`。

## 2. 初始化并声明服务

```bash
domain_cli init onboard-demo
domain_cli add-service receipt onboard-demo --title "登记回执"
```

`init` 生成包结构 v3 的仓库，`add-service` 生成 `services/receipt/`，并在 `domain.json` 登记处理器 `onboard-demo.receipt.process` 和同名业务。把契约改成下面的内容：

`onboard-demo/services/receipt/service.json`

```json
{
  "id": "onboard-demo.receipt",
  "version": 1,
  "title": "登记回执",
  "handler": "onboard-demo.receipt.process",
  "modes": ["none"],
  "input_schema": {
    "type": "object",
    "required": ["text"],
    "additionalProperties": false,
    "properties": { "text": { "type": "string", "title": "登记内容", "minLength": 1 } }
  },
  "output_schema": {
    "type": "object",
    "required": ["text", "file"],
    "additionalProperties": false,
    "properties": {
      "text": { "type": "string", "title": "登记内容" },
      "file": { "type": "string", "title": "回执文件" }
    }
  },
  "examples": [{ "title": "普通登记", "input": { "text": "3 号门送货" } }]
}
```

字段含义和更多声明见[业务建模与服务契约](modeling-and-catalog.md)。

## 3. 写处理器

处理器每次只推进一步：返回新的 `state` 和一个 `effect`。平台执行这个 effect，把结果作为 `receipt` 传给下一步。

`onboard-demo/services/receipt/src/handler.mjs`

```js
const refuse = (code, message) => Object.assign(new Error(message), { code });

function process({ input, state, receipt }) {
  if (!state) {
    const text = input.text.trim();
    if (!text) throw refuse("missing_text", "登记内容不能为空");
    return {
      state: { phase: "writing", text },
      effect: { kind: "file", name: "回执.txt", content: `${text}\n` },
    };
  }
  return {
    state,
    effect: {
      kind: "complete",
      files: [receipt.file_id],
      result: { text: state.text, file: receipt.file_id },
    },
  };
}

export const handlers = { "onboard-demo.receipt.process": process };
```

两步之间进程可能被回收，请求也可能换到另一台机器继续，所以进度只放在 `state` 里。规则见[处理器指南](runtime-handlers.md)。

## 4. 测试

`fixtures/` 里的样例按步骤协议回放，`receipts` 依次给出每一步的回执。

`onboard-demo/services/receipt/fixtures/ok.json`

```json
{
  "name": "正例",
  "input": { "text": " 3 号门送货 " },
  "receipts": [{ "file_id": "f1" }],
  "expect": { "kind": "complete", "files": ["f1"], "result": { "text": "3 号门送货" } }
}
```

`onboard-demo/services/receipt/tests/handler.test.mjs`

```js
import assert from "node:assert/strict";
import test from "node:test";
import { handlers } from "../src/handler.mjs";

const run = handlers["onboard-demo.receipt.process"];

test("同样的输入得到同样的步骤", () => {
  const step = { input: { text: " a " }, state: null, receipt: null };
  assert.deepEqual(run(step), run(step));
  assert.equal(run(step).effect.content, "a\n");
});
```

生成的反例 `fixtures/empty.json` 不用改。运行：

```bash
domain_cli ci onboard-demo
```

`ci` 依次执行 `check`、`test`、`build`，输出契约摘要、代码摘要，并写出 `onboard-demo/dist/onboard-demo-0.1.0.zip`。测试不需要 Host 和 Docker。

## 5. 签名构建

```bash
domain_cli keygen --out-private publisher.pem --out-public publisher.pub
domain_cli build onboard-demo --out service.zip \
  --sign-key publisher.pem --key-id demo-1 --publisher demo
domain_cli verify service.zip
```

私钥只留在构建端，不要提交到仓库。签名写在包内，签名后的 ZIP 摘要与未签名时不同。

## 6. 预检

预检回答“这个包能不能在集群部署上执行”。它只读取 ZIP 和目标配置，不启动服务。

```bash
export DEVDESK_SDK_HOST=/path/to/devdesk-host

node -e '
const { readFileSync, writeFileSync } = require("node:fs");
writeFileSync("target.json", JSON.stringify({
  service: "onboard-demo.receipt",
  version: 1,
  trusted_keys: [{ key_id: "demo-1", publisher: "demo", added_at: 0,
    public_key: readFileSync("publisher.pub", "utf8").trim() }],
}, null, 2));
'
domain_cli preflight service.zip --target target.json --inventory
domain_cli preflight service.zip --target target.json
```

第一条命令列出包需要的能力，输出 `checked: false`。第二条核对签名和部署条件，全部通过时输出 `checked: true`。错误含义见 [CLI 参考](../sdk/cli-and-packaging.md)。

## 7. 本地试装

拉取处理器沙箱镜像。Host 不会代为拉取：

```bash
docker pull node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
```

另开一个终端启动开发 Host，使用独立的数据目录：

```bash
cd ~/devdesk-lab
/path/to/devdesk-host --data "$PWD/dev-data" --web-dir /path/to/devdesk-core-web-0.6.0 --port 4317
```

启动时打印的“本机连接密钥文件”默认是 `~/.devdesk-host-auth/4317.token`。脚本和浏览器都用它建立会话，不要写进日志或仓库。

回到原终端，测试、构建、安装并激活：

```bash
export DEMO_HOST_URL=http://127.0.0.1:4317
export DEVDESK_VERIFY_BOOTSTRAP_FILE="$HOME/.devdesk-host-auth/4317.token"
domain_cli dev onboard-demo --url "$DEMO_HOST_URL"
```

命令最后输出包摘要和新的代次 `epoch`。也可以在浏览器打开 Host 地址，在“领域管理”里选择 ZIP、审阅权限、安装并激活。

激活后服务还不能被外部调用。先建项目，再启用服务并签发令牌。下面的脚本以操作员身份依次调用 `domain.project.create`、`service.publish` 和 `service.grant`，把项目编号和令牌写入 `grant.json`：

`prepare.mjs`

```js
import { readFileSync, writeFileSync } from "node:fs";

const base = process.env.DEMO_HOST_URL;
const access_token = readFileSync(process.env.DEVDESK_VERIFY_BOOTSTRAP_FILE, "utf8").trim();
const json = { "content-type": "application/json" };
const session = await fetch(new URL("/session", base), {
  method: "POST",
  headers: json,
  body: JSON.stringify({ access_token }),
});
if (!session.ok) throw new Error(`会话建立失败：${session.status}`);
const cookie = session.headers.get("set-cookie").split(";", 1)[0];

async function rpc(method, params) {
  const response = await fetch(new URL("/rpc", base), {
    method: "POST",
    headers: { ...json, cookie },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method, params }),
  });
  const reply = await response.json();
  if (reply.error) throw new Error(JSON.stringify(reply.error));
  return reply.result;
}

const { active, epoch } = await rpc("query.domain.active", {});
if (active?.id !== "onboard-demo") throw new Error("请先激活 onboard-demo");
const { id: project_id } = await rpc("domain.project.create", {
  domain_id: "onboard-demo",
  epoch,
  title: "试装",
  command_id: "create-1",
});
const scope = { project_id, service: "onboard-demo.receipt", version: 1 };
await rpc("service.publish", { ...scope, enabled: true });
const { token } = await rpc("service.grant", {
  ...scope,
  source: "demo-site",
  subject: "tester",
  role: "requester",
});
writeFileSync("grant.json", JSON.stringify({ scope, token }), { mode: 0o600 });
```

用服务客户端提交请求并取回文件：

`call.mjs`

```js
import { readFileSync } from "node:fs";

const { createServiceClient } = await import(`${process.env.SERVICE_CLIENT}/index.mjs`);
const { scope, token } = JSON.parse(readFileSync("grant.json", "utf8"));
const client = createServiceClient({ baseUrl: process.env.DEMO_HOST_URL, token, scope });

const { request_id } = await client.call("submit", {
  request_key: "demo-1",
  input: { text: " 3 号门送货 " },
  files: [],
});
for await (const event of client.events(request_id)) {
  console.log(event.type);
  if (["request.completed", "request.failed", "request.cancelled"].includes(event.type)) break;
}
const request = await client.call("get", { request_id });
const [file] = request.files;
console.log(request.status, request.result.text, file.name);
console.log(new TextDecoder().decode(await client.download(request_id, file)));
```

```bash
export SERVICE_CLIENT="$DEVDESK_SDK/service-client"   # 源码仓库里是 sdk/service-client
node prepare.mjs
node call.mjs
```

用同一个 `request_key` 再次提交会得到原请求，不会重复执行。

## 8. 声明执行能力

没有声明执行能力的包，预检只核对信任和事务目标，用了集群不支持的效果要到执行时才报错。上集群前在 `service.json` 列出处理器会返回的全部效果，部署方据此逐项授权：

```json
{
  "resources": {
    "execution_v1": { "version": 1, "effects": ["file", "complete"] }
  }
}
```

重新签名构建后，`preflight --inventory` 的 `needs` 就是部署方要写进能力快照 `grants` 的清单。目标配置没有快照时，预检返回 `invalid_capability_snapshot`。

开发 Host 对带声明的服务同样核对。再次试装前，准备一份能力配置，把环境变量 `DEVDESK_EXECUTION_PROFILE` 设为它的路径，然后重启 Host：

```json
{
  "services": {
    "onboard-demo.receipt": {
      "service": "onboard-demo.receipt",
      "version": 1,
      "authorized_digests": ["<ZIP 的 SHA-256>"],
      "capability_snapshot": {
        "version": 1,
        "source": "local",
        "expires_at": 1893456000000,
        "grants": ["handler:onboard-demo.receipt.process", "effects:file", "effects:complete"]
      }
    }
  }
}
```

`authorized_digests` 填 `dev` 生成的 `onboard-demo/dist/onboard-demo-0.1.0.zip` 的摘要，可用 `shasum -a 256` 计算。包内容变化后要更新，Host 每次核对都会重读这个文件。没有这份配置时，安装返回 `capability_denied`。

## 9. 发布到集群

把签名后的 `service.zip` 和公钥交给部署方。Control 和 Runtime 直接执行这个 ZIP，不需要重新打包，包里也不写任何地址或凭据。

- 部署和配置各角色：[运行时手册](../runtime/README.md)
- 信任方式、分发、灰度和回退：[发布与升级](../runtime/releases.md)

外部系统的接入代码只改 `baseUrl` 和令牌，见[领域界面与外部客户端](web-and-clients.md)。

## 下一步

- [业务建模与服务契约](modeling-and-catalog.md)：输入输出、人工交互、跨请求状态、依赖和工作流。
- [运行时处理器](runtime-handlers.md)：步骤协议、effect 与回执、外部业务事务。
- [测试与发布](testing-and-release.md)：试装检查、症状排查和版本升级。
