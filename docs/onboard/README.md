# 领域包上手指南

本目录教你从零开发一个领域包，并把它发布到生产。对应 DevDesk 0.6.0：清单格式 2、领域协议 3、Web SDK 1、Web Kit 0.6。

领域包是一个 ZIP，包含业务契约、处理器和可选的配置与页面。同一个 ZIP 可以装进开发 Host 试装，也可以由集群运行时执行。

## 主线

| 步骤 | 做什么 | 页面 |
|---|---|---|
| 1 | 初始化仓库 | [快速上手](quickstart.md) |
| 2 | 声明服务、数据和依赖 | [业务建模与服务契约](modeling-and-catalog.md) |
| 3 | 写处理器 | [运行时处理器](runtime-handlers.md) |
| 4 | 本地测试 | [测试与发布](testing-and-release.md) |
| 5 | 签名构建 | [CLI 与打包参考](../sdk/cli-and-packaging.md) |
| 6 | 按目标部署预检 | [快速上手](quickstart.md) |
| 7 | 装进开发 Host 试装 | [快速上手](quickstart.md) |
| 8 | 发布到集群 | [运行时手册](../runtime/README.md) |

先按[快速上手](quickstart.md)完整走一遍，再按需要读其余页面。外部系统接入和自带页面见[领域界面与外部客户端](web-and-clients.md)。

## 先理解这几个概念

- 领域：一类业务的契约、规则和处理器。包 `id` 决定数据归属，同一领域的不同版本共享数据。
- 服务：领域对外承诺的一项操作，由 `service.json` 声明输入、输出、交互和依赖，带整数版本。
- 请求：对服务的一次调用。平台保存它的状态、文件、待办和事件，可以查询、答复和取消。
- 处理器：服务的业务代码。每次只推进一步，进度由平台保存，所以请求可以在崩溃或换机器后继续。
- 项目：开发 Host 上的数据与权限边界。集群用项目编号限定一个部署的作用范围。

## 选择扩展点

| 需要 | 使用 |
|---|---|
| 接收输入，返回结果或文件 | 服务契约与处理器 |
| 等待提交人或复核人答复 | `interactive` 模式与 `interactions` |
| 按编号保存数据 | `state_get`、`state_put`，[随办结写入](runtime-handlers.md#写入和办结一起生效) |
| 识别图片、写表格 | 契约的 `materials` 与 `ocr`，见 [OCR](../sdk/ocr.md) |
| 调用其他服务 | `dependencies` |
| 扣款、库存等外部操作 | `transactions`，见[业务事务](../runtime/transactions.md) |
| 请 Agent 完成一步 | `effect: "workflow"` 的操作 |
| 多角色、多步骤的内部流程 | `catalog/` 中的工作流，只在开发 Host 运行 |
| Git、测试等工程能力 | `requires.extensions` 声明 L1 扩展，只在开发 Host 运行 |
| 接入内部 HTTP、OpenAPI 或 MCP 服务 | [集成模板](../design/reference/integrations.md) |
| 新的本机能力 | [外部 L1 扩展](../crates/devdesk-core/domain-protocol-and-extensions.md) |

动手前先查平台是否已经提供，规则见[复用 L0 与 L1 能力的开发标准](l0-l1-reuse-standard.md)。

## 环境

| 依赖 | 用途 |
|---|---|
| Node.js 24 或更高版本 | 运行 CLI、测试和页面构建 |
| Python 3.12 或更高版本，`jsonschema==4.26.0` | Schema 校验 |
| Docker | 试装时运行处理器沙箱，本地测试不需要 |
| 领域 SDK、`devdesk-host`、Web Core 的 0.6.0 制品 | 开发、预检与试装 |

走完主线不需要模型密钥和外部数据库。使用 Agent 岗位、识别服务或集群时再准备对应环境。

## 参考

- SDK：[SDK 总览](../sdk/README.md) · [内核 SDK 契约](../sdk/kernel-sdk.md) · [Worker 运行时](../sdk/worker-runtime.md) · [Web 工具链](../sdk/web-tooling.md)
- 设计：[领域服务](../design/domain-services.md) · [领域平台架构](../design/domain-platform.md) · [领域服务运行时架构](../design/domain-service-runtime.md)
- 例子：[来件登记测试包](../../tests/fixtures/intake/build.py) · [领域接入包](../plugins/domain-onboarding.md) · [软件开发包](../plugins/software-development.md) · [双域演练](business-pair.md)
