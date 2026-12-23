# Worker 运行时与沙箱契约

DevDesk 支持纯 ESM 和原生 WASM 领域入口。ESM 由 Host 的引导模块在只读、禁网的 Docker 容器中加载。WASM 由 Host 的 `wasmi` 运行时执行。[WASM ABI v1](#7-wasm-abi-v1)

## 1. 引导模块与双源同构

- **内核嵌入副本**：`crates/adapters/runtime/domain-worker.mjs`（由 `crates/adapters/src/domain_packages/worker.rs` 通过 `include_str!` 编译编入 `devdesk-host`）。
- **SDK 分发副本**：`sdk/domain/worker/bootstrap.mjs`（随 `devdesk-domain-sdk` 制品交付，并通过 `@devdesk/domain-sdk/worker` 导出）。
- 两份文件**逐字节完全一致**，协议版本常数 `API = 2`，保证本地调试行为与 Host 线上沙箱一致。

## 2. 纯 ESM 入口契约

领域包的运行入口路径在 `domain.json` 的 `runtime.entry` 中声明（ESM 必须匹配 `^runtime/.+[.]mjs$`）。处理器可用 `entry` 指定独立入口 `services/<服务>/<文件>.mjs`，每个入口使用各自的 Worker。入口需遵守以下规则：

1. **单文件、零外部依赖**：容器内仅挂载 `/bootstrap.mjs` 与 `/entry.mjs`，入口不能 `import` 相对路径本地文件，也不能依赖 `node_modules` 或网络资源。
2. **仅导出 `handlers` 具名对象**：不得读写 `stdin`/`stdout`、不得访问环境变量或本地文件系统。每个键值对应 `domain.json` `runtime.handlers` 中声明的处理器名称：

```js
export const handlers = {
  "my-domain.order.validate": (input, core) => {
    if (!input.order?.order_number) {
      throw Object.assign(new Error("订单缺少编号"), { code: "order_number_missing" });
    }
    return { valid: true, /* ... */ };
  },
};
```

3. **同步或异步皆可**：引导模块以 `await handlers[handler](input, core)` 调用；返回值必须能被 `JSON.stringify` 序列化，且通过处理器声明的 `output_schema` 校验。

## 3. ESM Worker JSON-RPC 2.0 协议

Host 使用 `--serve` 启动常驻 Worker，标准输入和输出各按 NDJSON 保持一行一条请求或响应。处理器本地调试也支持单次模式，收到一条请求并输出响应后退出。

### `describe`（激活握手）

Host 在激活领域包时发送 `describe`，验证引导协议版本以及入口实际导出的处理器集合是否与清单完全一致：

- **请求**：
  ```json
  { "jsonrpc": "2.0", "id": "1", "method": "describe", "params": {} }
  ```
- **响应**：
  ```json
  { "jsonrpc": "2.0", "id": "1", "result": { "api": 2, "handlers": ["pkg.a", "pkg.b"] } }
  ```
  引导模块自动将 `Object.keys(handlers)` 按字典序排序返回。Host 要求 `result.api === 2` 且 `result.handlers` 与清单中归属该入口的 `runtime.handlers` 键集合完全吻合。

### `invoke`（处理器调用）

- **请求**：
  ```json
  {
    "jsonrpc": "2.0",
    "id": "2",
    "method": "invoke",
    "params": {
      "handler": "my-domain.order.validate",
      "input": { "order": {} },
      "core": { "entities": [], "truncated": false }
    }
  }
  ```
- **成功响应**：
  ```json
  { "jsonrpc": "2.0", "id": "2", "result": { "valid": true } }
  ```

## 4. 错误分类与 Host 映射

引导模块将所有错误封装为 JSON-RPC 错误码 `-32000`，并通过 `error.data.refused` 区分“处理器业务拒绝”与“运行时基础设施故障”：

| 发生阶段 / 原因 | Worker 输出 `error.data` | Host 映射错误码 | 说明 |
|---|---|---|---|
| 处理器主动抛出带合法 `code`（正则 `/^[a-z][a-z0-9_]{0,63}$/`）的错误 | `{ "code": "<handler_code>", "refused": true }` | `domain_handler_rejected` | 保留处理器消息，并将 `{ handler, handler_code }` 写入错误上下文 |
| 处理器抛出无 `code`、非法 `code`、非 Error 值，或返回值不可 JSON 序列化（如 `BigInt`） | `{ "code": "handler_failed", "refused": true }` | `domain_handler_rejected` | `handler_code` 归一化为 `"handler_failed"` |
| 请求不是合法 JSON、入口语法错误、未导出非数组对象 `handlers`、缺少目标处理器、处理器非函数或未知 RPC method | `{ "code": "worker_failed" }`（无 `refused`） | `domain_worker_failed` | 判定为 Worker/入口异常，而非正常业务拒绝 |
| 容器非零退出、输出截断、响应非 JSON-RPC 或 `id` 不匹配 | — | `domain_worker_failed` | 附加脱敏后的 Docker stderr 摘要 |
| `describe` 激活握手超时（Host 返回 `needs_reconciliation`） | — | `domain_worker_unavailable` | 标记为技术性未生效（`technical_not_applied`），提示检查 Docker 就绪状态 |
| `invoke` 超过 15 秒未返回 | — | `needs_reconciliation` | Host 移除该容器，标记为技术性未生效 |
| Docker Daemon 不可用 | — | `docker_daemon_unavailable` | 容器无网络且无写挂载，标记为技术性未生效 |

> 注意：证据验证器（`operation_evidence.verifier`）判定不允许放行时应**正常返回** `{ "allowed": false, "reason": "..." }`，不要通过抛异常表达拒绝。

## 5. Host Docker 沙箱隔离边界

`crates/adapters/src/domain_packages/worker.rs` 按领域包摘要和入口复用容器，启动时始终使用下列隔离参数。Host 通过 `GET /capabilities` 的 `worker` 对象向客户端公开这些边界：

| 参数 / 维度 | 强制取值 | 说明 |
|---|---|---|
| 基础镜像 | `node-24` 固定摘要 `sha256:4660b1ca8b28d6d1906fd644abe34b2ed81d15434d26d845ef0aced307cf4b6f` | 以 `node@<摘要>` 和 `--pull=never` 启动，须提前在宿主机拉取该镜像 |
| 生命周期 | 常驻处理，按包摘要和入口隔离 | 空闲、调用次数达上限、版本停用或运行时故障时由 Host 回收。上限见 `/capabilities` 的 `worker.pool` |
| 网络隔离 | `--network=none` | 完全断网，无法发起任何外部请求 |
| 文件系统 | `--read-only` | 根文件系统只读；仅以 `readonly` 绑定挂载两个 `0444` 临时文件：`/bootstrap.mjs` 与 `/entry.mjs` |
| 权限降级 | `--cap-drop=ALL`、`--security-opt=no-new-privileges` | 剥离全部 Linux Capabilities 并禁止提权 |
| 资源配额 | `--memory=128m`、`--cpus=1`、`--pids-limit=48` | 限制内存、CPU 与进程数防滥用 |
| 超时控制 | `invoke` 宿主侧 **15 秒**；`describe` 宿主侧 **45 秒** | 超时后 Host 终止并移除容器。新容器先完成握手，冷启动不计入 `invoke` 时限 |

## 6. 本地离线调试与回归测试

### 直接用 SDK 引导模块单步测试处理器

开发阶段无需启动 Docker 或 Host，可直接通过管道向引导模块喂入 JSON-RPC 请求：

```bash
# 从仓库根目录生成不依赖任何产品包的 Worker
export DEVDESK_SDK="$PWD/sdk/domain"
worker_dir="$(mktemp -d)"
python3 tests/fixtures/intake/build.py "$worker_dir/fixture.zip"
unzip -p "$worker_dir/fixture.zip" runtime/worker.mjs > "$worker_dir/worker.mjs"
# 1. 验证 describe 握手与导出的处理器列表
printf '%s\n' '{"jsonrpc":"2.0","id":"1","method":"describe","params":{}}' |
  node "$DEVDESK_SDK/worker/bootstrap.mjs" "$worker_dir/worker.mjs"

# 2. 调用单个处理器（可手工传入模拟的 core 对象）
printf '%s\n' '{"jsonrpc":"2.0","id":"2","method":"invoke","params":{"handler":"intake-register.save","input":{"title":"A","category":"normal","confirmed":true},"core":{"entities":[{"data":{"title":"A"}}],"truncated":false}}}' |
  node "$DEVDESK_SDK/worker/bootstrap.mjs" "$worker_dir/worker.mjs"
```

### 运行仓库内置 Worker 契约测试

在 DevDesk 源码仓库中，可使用 Node 内置测试运行器验证引导模块的握手、入参透传、错误分类与序列化异常行为：

```bash
node --test tests/entrypoints/domain_worker.mjs
```

## 7. WASM ABI v1

`runtime.entry` 指向 `runtime/` 内的 `.wasm` 文件。模块使用核心 WebAssembly 二进制格式 v1，大小不设上限，导入表为空，包括 WASI。字段 `api: 2` 仍用于 `describe` 握手。`handlers` 必须按名称排序，与清单声明一致。`invoke` 接收 `handler`、`input` 与 `core`。

| 导出 | 约定 |
|---|---|
| `memory` | 模块的线性内存 |
| `devdesk_alloc(i32) -> i32` | 接收 UTF-8 请求字节数，返回非负地址供运行时写入 |
| `devdesk_handle(i32, i32) -> i64` | 接收请求地址和长度，返回高 32 位为响应地址、低 32 位为响应字节数的整数 |

每次请求使用独立实例。请求和响应均为 UTF-8 JSON-RPC 2.0，响应需要保留请求 `id`，并包含 `result` 或 `error`。调用结束前须保持响应内存有效。请求及响应大小不设上限。Host 将线性内存限制在 128 MiB，并为每次调用提供 5,000 万燃料。[Host WASM 运行时](../../crates/adapters/src/domain_packages/wasm_worker.rs)

`devdesk-domain test` 在内存受限的 Node 子进程中执行握手和骨架中的调用测试，单次超时 15 秒。SDK 还提供 `@devdesk/domain-sdk/wasm` 的 `inspectWasmModule`、`invokeWasm`，以及 `@devdesk/domain-sdk/wasm-runner`。同步 API 由调用者安排执行时限。[CLI 与打包参考](cli-and-packaging.md)

## 相关文档

- [内核 SDK 契约](kernel-sdk.md)
- [CLI 与打包参考](cli-and-packaging.md)
- [适配器领域包与运行管理](../crates/devdesk-adapters/domain-packages-and-experience.md)
- [安全与沙箱设计](../design/security.md)
