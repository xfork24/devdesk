# 领域 SDK（`@devdesk/domain-sdk`）

`@devdesk/domain-sdk`（当前版本 `0.6.0`，位于 `sdk/domain/`，要求 `Node >= 24`）是构建、校验与调试 DevDesk 领域 ZIP 所需的完整工具与契约集合。使用发行版 SDK 制品，领域作者只需 Node 24、Python（含 `jsonschema`）与自己的领域源码目录即可独立完成静态校验、Web 构建和 ZIP 打包，无需检出内核 Rust 源码或 Web Core 源码。

## 1. 目录结构与导出面

发行版 `devdesk-domain-sdk-0.6.0.tar.gz` 解包后（以及源码仓内的 `sdk/domain/`）包含以下文件布局：

| 路径 | 来源 / 角色 | 说明 |
|---|---|---|
| `package.json` | 包元数据与 `exports` | 定义命令 `devdesk-domain` 以及 Worker、WASM、Schema 和 Web 工具导出 |
| `cli/devdesk-domain.mjs` | 主 CLI | 初始化、校验、测试、打包、签名和核对领域包 |
| `cli/usage-index.mjs` | 引用索引 CLI | 计算并检查配置目录反向引用索引（内核检查脚本与领域构建共用同一实现） |
| `lib/` | 打包与校验核心库 | `sdk.mjs`（SDK 定位与能力协商）、`package.mjs`（目录装配与 `catalog/` 转换）、`usage-index.mjs`（反向索引算法）、`zip.mjs`（无外部依赖的确定性 ZIP 读写）、`validate.py`（批量 JSON Schema 校验器） |
| `worker/bootstrap.mjs` | Worker 引导模块 | 与 Host 嵌入的 `crates/adapters/runtime/domain-worker.mjs` 字节完全一致，用于本地离线调试领域处理器 |
| `worker/wasm-runner.mjs`、`lib/wasm*.mjs` | WASM ABI v1 | 检查和调用原生 WASM，提供 Rust 示例源码及预编译骨架 |
| `schemas/` | JSON Schema | 包、前端贡献、对象类型、集成模板、领域模型、能力发现、工作流、RPC、调度和配置引用 |
| `lib/materials/` | 材料处理与隔离试装 | 读取材料、校验规则、试算、制表、校验回读以及独立核算。安装发行版根目录 `requirements.txt` 会一并安装处理器所需的 Python 包 |
| `kernel/` | 内核配置目录副本 | 包含 `kernel/core/` 与 `kernel/engineering/`，供构建工具将采用的平台工具映射为 `requires.handlers` |
| `web/` | Web 类型声明（`.d.ts`） | 发行时由 `tsc -p web/tsconfig.sdk.json` 生成，提供 `web/sdk/domain-sdk.d.ts` 与 `web/kit/kit-main.d.ts` |
| `catalog.json` | Host 能力快照 | 发行时由 `devdesk-host capabilities --describe` 生成，记录 Host 版本、格式与协议版本、平台处理器、内核输入、扩展组与 RPC 清单 |
| `vite.mjs` | Vite 构建配置工厂 | 导出 `createDomainConfig()`，将共享 Web 运行时外部化并输出 `workbench.mjs` 与分块 |
| `eslint.mjs` | ESLint 扁平配置工厂 | 导出 `createDomainEslintConfig()`，守卫 Web SDK 导入、全局对象与入口组件导出边界 |
| `tsconfig.web.json` | TypeScript 编译基线 | 供领域 `web/tsconfig.json` 通过 `extends` 继承 |
| `testing.mjs` | 服务测试夹具 | 导出为 `@devdesk/domain-sdk/testing`，按 Host 的服务步骤协议运行服务 |
| `templates/`、`rules/` | 基础模板与编写规则 | 供 `init`、`template upgrade` 和 `rules` 使用 |
| `service-client/` | 外部平台客户端 | 源码在 `sdk/service-client/`（`@devdesk/service-client`），供外部 JS/TS 程序用服务凭据调用领域服务，含重试、断点续传、请求进度 SSE 和 Webhook 验签 |

## 2. 发行制品组装链路（`scripts/release/package.sh sdk`）

执行 `./scripts/release/package.sh sdk` 时，发布脚本从内核与 Web 源码采集最新契约，组装出 `dist/devdesk-domain-sdk-0.6.0.tar.gz`，附带 `.sha256` 校验文件。材料处理所需的解释器、原生工具与离线安装方式见[双表日报接入指南](grouped-reports.md)。

领域包可复用 [OCR 与 Excel 读写](office-materials.md)，在项目内处理已封存的图片和工作簿。

```mermaid
flowchart LR
  Host["cargo build -p devdesk-host"] -->|"devdesk-host capabilities --describe"| Cat["catalog.json"]
  Web["web/tsconfig.sdk.json"] -->|"tsc --outDir .../web"| Types["web/ (.d.ts)"]
  Schemas["schemas/"] --> Stage["stage/devdesk-domain-sdk-0.6.0/"]
  Kernel["kernel/core + kernel/engineering"] --> Stage
  SdkSrc["sdk/domain/{cli,lib,worker,templates,rules,testing.mjs,vite.mjs,eslint.mjs,tsconfig.web.json,package.json}<br/>sdk/service-client"] --> Stage
  Cat --> Stage
  Types --> Stage
  Stage --> Tar["devdesk-domain-sdk-0.6.0.tar.gz (+ .sha256)"]
```

关键装配细节：

1. 编译 `devdesk-host`（macOS 下自动签名），运行 `devdesk-host capabilities --describe > catalog.json` 固化当前 Host 的完整能力目录。
2. 运行 `web/node_modules/.bin/tsc -p web/tsconfig.sdk.json --outDir <stage>/web`，仅导出 `@devdesk/web-sdk` 与 `@devdesk/web-kit` 的 TypeScript 声明文件；浏览器运行时的 ES 模块（`/assets/devdesk-ui.mjs`、`/assets/devdesk-kit.mjs`）随 `web` 制品（`devdesk-core-web-*.tar.gz`）发布，不在 SDK 中重复分发。
3. 复制所需 Schema、`kernel/core/`、`kernel/engineering/`、SDK 的 CLI、库、ESM 与 WASM Worker、前端工具配置以及带哈希的 Python 依赖清单。
4. 用 `scripts/release/archives.py` 归一化归档时间、权限和属主，生成同名 `.sha256` 文件。

## 3. 独立发行 SDK 与仓内使用对比

| 维度 | 独立发行 SDK（外部领域仓库 / CI） | 源码仓内直接开发（`plugins/`） |
|---|---|---|
| SDK 定位 | 解压 `devdesk-domain-sdk-0.6.0.tar.gz` 并设置 `DEVDESK_SDK` 或传 `--sdk` | 直接运行 `node sdk/domain/cli/devdesk-domain.mjs`，`loadSdk()` 自动向上回退查找仓库根目录的 `schemas/`、`kernel/` 与 `crates/adapters/runtime/domain-worker.mjs` |
| Web 类型声明 | 指向解包目录的 `sdk/domain/web/sdk/domain-sdk.d.ts` 与 `kit/kit-main.d.ts` | `tsconfig.json` 的 `paths` 优先指向 `sdk/domain/web/...`，未生成时自动回退至 `web/src/sdk/domain-sdk.ts` 与 `web/src/kit/kit-main.ts` |
| 依赖要求 | Node 24、Python 3 + `jsonschema`、领域 `web/` 自身 npm 依赖 | 同左（若需刷新 `catalog.json` 或重打包 SDK，则另需 Rust 工具链） |

## 4. 文档导航

### 本目录

- [内核 SDK 契约（`kernel-sdk.md`）](kernel-sdk.md)：L0/L1/L2/L3 分层扩展模型、包格式与大小限制、`/capabilities` 能力协商与错误码、内核输入、`domain` 工具、`operation_evidence`、`entity_types` 与项目接入。
- [CLI 与打包参考（`cli-and-packaging.md`）](cli-and-packaging.md)：`devdesk-domain` 全部子命令与 `usage-index.mjs` 完整命令参数、校验阶段、目录转换规则、环境变量与退出码。
- [Worker 运行时与沙箱契约（`worker-runtime.md`）](worker-runtime.md)：纯 ESM 入口规范、JSON-RPC 2.0 协议、错误分类、Docker 沙箱隔离参数与本地测试方法。
- [Web 工具链与 UI 契约（`web-tooling.md`）](web-tooling.md)：`ui` 清单声明、W1–W11 规则、`vite.mjs` 外部化机制、`eslint.mjs` 边界规则、`tsconfig.web.json` 与 `--devdesk-*` 设计令牌。
- [文档、图像、OCR 与 Excel](office-materials.md) · [材料处理修订 4](material-v4.md) · [项目 OCR 引擎](ocr.md) · [双表日报](grouped-reports.md)

### 相关文档

- [领域开发者上手指南](../onboard/README.md) · [快速入门](../onboard/quickstart.md)
- [Web Core 总览](../web/README.md) · [Web SDK 运行时参考](../web/sdk.md) · [Web Kit 组件参考](../web/kit.md)
- [软件开发领域包](../plugins/software-development.md) · [领域接入包](../plugins/domain-onboarding.md)
- [内核配置目录](../kernel/README.md)
