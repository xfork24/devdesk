# 领域 SDK（`@devdesk/domain-sdk`）

领域 SDK 用来开发、校验、构建和预检领域 ZIP。当前版本 `0.6.0`，源码在 `sdk/domain/`，要求 Node 24 或更高版本，Schema 校验另需 Python 和 `jsonschema`。使用发行版 SDK 时不需要检出内核或 Web Core 源码。

同一个 ZIP 可以装进开发 Host，也可以在满足条件时由集群运行时执行。开发流程见[上手指南](../onboard/README.md)，部署和运维见[运行时手册](../runtime/README.md)。

## 1. 目录结构与导出面

| 路径 | 内容 |
|---|---|
| `cli/devdesk-domain.mjs` | 主 CLI：初始化、校验、测试、构建、签名、预检和开发推送，见 [CLI 与打包](cli-and-packaging.md) |
| `cli/usage-index.mjs` | 计算并检查配置目录的反向引用索引 |
| `lib/` | 包装配、v3 链接器、能力协商、确定性 ZIP、签名和 Schema 校验 |
| `lib/transaction.mjs` | 导出为 `@devdesk/domain-sdk/transaction`，生成并检查 `transaction` 效果。v3 服务不能直接导入 npm 包，用法见[处理器指南](../onboard/runtime-handlers.md#外部业务事务) |
| `lib/materials/` | 材料读取、识别、制表、校验回读和隔离试装 |
| `testing.mjs` | 导出为 `@devdesk/domain-sdk/testing`，按 Host 的步骤协议运行服务 |
| `worker/bootstrap.mjs` | 处理器引导模块，与 Host 内嵌的 `crates/adapters/runtime/domain-worker.mjs` 逐字节相同 |
| `worker/wasm-runner.mjs`、`lib/wasm*.mjs` | 检查和调用 WASM ABI v1 模块，提供 Rust 骨架 |
| `templates/`、`rules/` | 包结构 v3 模板与编写规则，供 `init`、`template upgrade`、`rules` 使用 |
| `target/` | 目标系统的适配器模板与一致性测试，供 `target init`、`target check` 使用，见[接入目标系统](target-adapter.md) |
| `vite.mjs`、`eslint.mjs`、`tsconfig.web.json` | 自带页面的构建、边界检查和类型基线，见 [Web 工具链](web-tooling.md) |
| `catalog.json` | Host 能力快照，记录格式与协议版本、平台处理器、扩展和 RPC |

下列目录只在发行归档中与 SDK 同级。源码仓内由 `loadSdk()` 从仓库根目录取得对应内容。

| 路径 | 来源 |
|---|---|
| `schemas/` | 仓库 `schemas/` 中构建所需的 Schema |
| `kernel/` | `kernel/core/` 与 `kernel/engineering/`，用来推导 `requires.handlers` |
| `web/` | Web SDK 与 Web Kit 的 `.d.ts` 声明 |
| `service-client/` | `@devdesk/service-client` 的服务客户端 |
| `requirements.txt`、`schema-requirements.txt` | 带哈希的 Python 依赖清单。后者只含 Schema 校验依赖 |

## 2. 组装发行制品

```bash
./scripts/release/package.sh sdk            # dist/devdesk-domain-sdk-0.6.0.tar.gz 与 .sha256
./scripts/release/package.sh sdk-template   # 刷新 v3 模板随附的构建 SDK
```

1. 编译 `devdesk-host`，或使用 `DEVDESK_SDK_HOST` 指定的二进制，运行 `capabilities --describe` 写出 `catalog.json`。
2. 用 `web/tsconfig.sdk.json` 生成类型声明。浏览器运行模块 `/assets/devdesk-ui.mjs` 与 `/assets/devdesk-kit.mjs` 随 `web` 制品发布，SDK 不重复携带。
3. 复制 CLI、库、Worker、模板、规则、Schema、内核目录和 Python 依赖清单。
4. 用 `scripts/release/archives.py` 统一归档时间、权限和属主。

仓库里提交的 `sdk/domain/catalog.json` 是某次生成的快照，可能落后于当前 Host。核对目标环境时使用 `verify --url` 或 `discover --url`。

## 3. 发行 SDK 与仓内使用

| | 发行 SDK | 源码仓内 |
|---|---|---|
| 定位 SDK | 解压后设置 `DEVDESK_SDK`，或传 `--sdk` | 直接运行 `node sdk/domain/cli/devdesk-domain.mjs` |
| Web 类型 | `$DEVDESK_SDK/web/sdk/domain-sdk.d.ts` 与 `web/kit/kit-main.d.ts` | 未生成声明时，`paths` 回退到 `web/src/sdk/domain-sdk.ts` 与 `web/src/kit/kit-main.ts` |
| 额外依赖 | 无 | 刷新能力快照或重新打包时需要 Rust 工具链 |

`init` 生成的 v3 仓库自带一份构建 SDK（`.devdesk/ci/sdk.tar.gz`），未设置 `DEVDESK_SDK` 时由 `build.sh` 使用，不含 `target/`。它只随 `sdk-template` 更新，更新方式见 [CLI 与打包](cli-and-packaging.md#20-包结构-v3基础模板与托管文件)。

## 4. 外部调用方使用的服务客户端

`@devdesk/service-client` 的源码在 `sdk/service-client/`，可运行于 Node 24 和浏览器，不含第三方依赖。

| 导出 | 适用端点 | 内容 |
|---|---|---|
| `.` | 开发 Host、集群 Control | `createServiceClient`：提交、查询、分块上传、下载、请求事件与范围事件流。另有 `verifyWebhook`、`parseSse`、`ServiceError` |
| `./transactions` | 仅集群 Control | `createTransactionClient`：审批、核对和补偿业务事务 |
| `./types` | — | 由 Schema 生成的类型 |

用法见 [领域界面与外部客户端](../onboard/web-and-clients.md#服务客户端)。

## 5. 文档导航

- [内核 SDK 契约](kernel-sdk.md)：分层、包格式、服务契约、能力协商、内核输入、领域工具与证据门禁
- [CLI 与打包参考](cli-and-packaging.md)：全部子命令、校验阶段、构建规则、环境变量和退出码
- [Worker 运行时与沙箱](worker-runtime.md)：入口规范、JSON-RPC 协议、错误分类、隔离参数、WASM ABI
- [接入目标系统](target-adapter.md)：银行、库存等外部系统的适配器模板、一致性测试和部署配置
- [Web 工具链](web-tooling.md)：`ui` 声明、W1–W11 规则、Vite、ESLint、设计令牌
- 材料处理：[文档、图像与 Excel](office-materials.md) · [表单定位、校准与多表报表](material-v4.md) · [OCR 引擎](ocr.md) · [双表日报示例](grouped-reports.md)
- 相关：[Web SDK 参考](../web/sdk.md) · [Web Kit 参考](../web/kit.md) · [内置领域包](../plugins/README.md) · [内核配置目录](../kernel/README.md)
