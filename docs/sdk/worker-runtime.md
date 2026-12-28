# Worker 运行时与沙箱契约

领域包的处理器有两种入口：纯 ESM 和原生 WASM。ESM 在只读、禁网的 Docker 容器里由 Host 的引导模块加载，WASM 由 Host 内的 `wasmi` 执行。开发 Host 和集群 runtime 使用同一个执行器、同一份引导模块。

本页说明入口格式、协议、错误映射和沙箱限制。服务处理器怎样一步步推进请求，见[运行时处理器](../onboard/runtime-handlers.md)。

## 1. 引导模块

| 副本 | 位置 |
|---|---|
| 内核嵌入 | `crates/adapters/runtime/domain-worker.mjs`，由 `domain_packages/worker.rs` 用 `include_str!` 编入 `devdesk-host` |
| SDK 分发 | `sdk/domain/worker/bootstrap.mjs`，导出为 `@devdesk/domain-sdk/worker` |

两份文件逐字节一致，协议版本 `API = 2`。

## 2. ESM 入口

入口由 `domain.json` 的 `runtime.entry` 声明，路径匹配 `^runtime/.+[.]mjs$`。处理器可以用自己的 `entry` 指定 `services/<服务>/<文件>.mjs`，每个入口使用各自的 Worker。

- 单文件：容器只挂载 `/bootstrap.mjs` 和 `/entry.mjs`。包里的入口不能 `import` 本地文件或 `node_modules`。v3 源码可以拆成多个模块并引用 `#shared/<库>`，`build` 会链接成单个入口，规则见 [CLI 与打包参考](cli-and-packaging.md#20-包结构-v3基础模板与托管文件)。
- 只导出 `handlers`：键为 `runtime.handlers` 声明的处理器名。入口自己不读写 `stdin`、`stdout`，不访问网络。
- 返回 JSON 值：同步或异步都可以，返回值要能序列化，并通过处理器的 `output_schema` 校验。

```js
export const handlers = {
  "my-domain.order.validate": (input, core) => {
    if (!input.order?.order_number) {
      throw Object.assign(new Error("订单缺少编号"), { code: "order_number_missing" });
    }
    return { valid: true };
  },
};
```

Worker 会被多个请求复用，也会随时被回收。模块级变量只能放常量，请求的进度要写进返回的 `state`。

## 3. JSON-RPC 协议

Host 用 `--serve` 启动常驻 Worker，按 NDJSON 一行一条收发。不带 `--serve` 时引导模块处理一条请求后退出，适合本地调试。

| 方法 | 用途 | 结果 |
|---|---|---|
| `describe` | 激活和新容器就绪前的握手 | `{ "api": 2, "handlers": [...] }`，名称按字典序排列。Host 要求它与清单中归属该入口的处理器完全一致 |
| `invoke` | 调用处理器 | 处理器的返回值 |
| `ping` | 探活 | `{ "api": 2, "ok": true }` |

```json
{"jsonrpc":"2.0","id":"2","method":"invoke","params":{"handler":"my-domain.order.validate","input":{"order":{}},"core":{"entities":[],"truncated":false}}}
```

## 4. 错误映射

引导模块把错误统一写成 JSON-RPC 错误 `-32000`，`error.data.refused` 区分业务拒绝和运行故障。

| 原因 | `error.data` | Host 错误码 |
|---|---|---|
| 处理器抛出带合法 `code` 的错误，正则为 `^[a-z][a-z0-9_]{0,63}$` | `{ "code": "<code>", "refused": true }` | `domain_handler_rejected`，上下文含 `handler` 与 `handler_code` |
| 抛出的错误没有合法 `code`，或返回值不能序列化 | `{ "code": "handler_failed", "refused": true }` | `domain_handler_rejected` |
| 请求不是 JSON、入口加载失败、没有导出 `handlers`、处理器不存在、方法未知 | `{ "code": "worker_failed" }` | `domain_worker_failed` |
| 容器异常退出、输出不是 JSON-RPC、`id` 不匹配 | 无 | `domain_worker_failed`，附脱敏后的 stderr 摘要 |
| `describe` 超时 | 无 | `domain_worker_unavailable`，按未生效处理 |
| `invoke` 超过 15 秒 | 无 | `domain_worker_timeout`，移除容器，按未生效处理。服务步骤会自动重试 |
| Docker 不可用 | 无 | `docker_daemon_unavailable`，按未生效处理 |

证据验证器（`operation_evidence.verifier`）不放行时正常返回 `{ "allowed": false, "reason": "..." }`，不要抛异常。

## 5. 沙箱限制

容器按包摘要和入口复用。`GET /capabilities` 的 `worker` 对象公开当前取值。

| 维度 | 取值 |
|---|---|
| 镜像 | `node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f`（Node 24），以 `--pull=never` 启动，需要提前拉取 |
| 网络 | `--network=none` |
| 文件系统 | `--read-only`，只挂载两个只读文件 |
| 权限 | `--cap-drop=ALL`、`--security-opt=no-new-privileges` |
| 配额 | 内存 128 MB、1 CPU、48 个进程 |
| 时限 | `invoke` 15 秒，`describe` 45 秒。冷启动不计入 `invoke` |
| 回收 | 空闲超时、调用次数到上限、版本停用或运行故障时移除，数值见 `worker.pool` |

```bash
docker pull node@sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f
```

## 6. 本地调试

不需要 Docker 或 Host，直接把请求送进引导模块。以下命令在 DevDesk 仓库根目录运行：

```bash
export DEVDESK_SDK="$PWD/sdk/domain"
worker_dir="$(mktemp -d)"
python3 tests/fixtures/intake/build.py "$worker_dir/fixture.zip"
unzip -p "$worker_dir/fixture.zip" runtime/worker.mjs > "$worker_dir/worker.mjs"

printf '%s\n' '{"jsonrpc":"2.0","id":"1","method":"describe","params":{}}' |
  node "$DEVDESK_SDK/worker/bootstrap.mjs" "$worker_dir/worker.mjs"

printf '%s\n' '{"jsonrpc":"2.0","id":"2","method":"invoke","params":{"handler":"intake-register.save","input":{"title":"A","category":"normal","confirmed":true},"core":{"entities":[{"data":{"title":"A"}}],"truncated":false}}}' |
  node "$DEVDESK_SDK/worker/bootstrap.mjs" "$worker_dir/worker.mjs"
```

引导模块的握手、入参透传、错误分类和序列化由 `node --test tests/entrypoints/domain_worker.mjs` 覆盖。

## 7. WASM ABI v1

`runtime.entry` 指向 `runtime/` 内的 `.wasm` 文件。模块使用核心 WebAssembly 二进制格式 v1，导入表为空，不支持 WASI。协议与 ESM 相同，`describe` 返回 `api: 2` 和按名称排序的 `handlers`。

| 导出 | 约定 |
|---|---|
| `memory` | 模块的线性内存 |
| `devdesk_alloc(i32) -> i32` | 接收请求字节数，返回供 Host 写入的非负地址 |
| `devdesk_handle(i32, i32) -> i64` | 接收请求地址和长度，返回值高 32 位是响应地址，低 32 位是响应字节数 |

每次请求使用独立实例。请求和响应都是 UTF-8 JSON-RPC 2.0，响应保留请求 `id`，内存在调用结束前保持有效。线性内存上限 128 MiB，每次调用 5,000 万燃料，见 [`wasm_worker.rs`](../../crates/adapters/src/domain_packages/wasm_worker.rs)。

`devdesk-domain test` 在内存受限的 Node 子进程中执行握手和用例，单次 15 秒。自行编写测试时可使用 `@devdesk/domain-sdk/wasm` 的 `inspectWasmModule`、`invokeWasm`，或 `@devdesk/domain-sdk/wasm-runner`。同步 API 由调用者自己安排时限。

## 相关文档

- [内核 SDK 契约](kernel-sdk.md) · [CLI 与打包参考](cli-and-packaging.md)
- [适配器领域包与运行管理](../crates/devdesk-adapters/domain-packages-and-experience.md) · [安全与沙箱设计](../design/security.md)
