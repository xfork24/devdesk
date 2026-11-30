# 仓库地图

应用从 `crates/host/src/main.rs` 启动。Host 创建具体适配器，将它们注入 core 的 Engine，再提供 HTTP 服务和后台调度。domain 提供各层共享的业务对象和纯规则。

## Rust 包

| 包 | 入口 | 读代码时关注什么 |
|---|---|---|
| devdesk-domain | [lib.rs](../../crates/domain/src/lib.rs) | 类型关系、校验和规则求值；不执行 I/O |
| devdesk-core | [lib.rs](../../crates/core/src/lib.rs)、[ports.rs](../../crates/core/src/ports.rs) | Engine、命令/查询、状态变化和外部能力接口 |
| devdesk-adapters | [lib.rs](../../crates/adapters/src/lib.rs) | SqliteStore、FileArtifacts、execution_adapters 及外部协议 |
| devdesk-engineering | [lib.rs](../../crates/engineering/src/lib.rs) | 工程扩展组、工具语义与受保护路径 |
| devdesk-engineering-adapters | [lib.rs](../../crates/engineering-adapters/src/lib.rs) | Git、GitHub、工作树与项目测试端口 |
| devdesk-host | [main.rs](../../crates/host/src/main.rs)、[workspace.rs](../../crates/host/src/workspace.rs) | HTTP、生命周期、项目路由、装配和调度 |

Host 装配内核和工程扩展。通用适配器依赖 core 和 domain，工程适配器使用内核端口及工程扩展描述符。运行时 Engine 通过 trait 调用具体适配器。见[分层设计](../design/layers.md)。

## Rust 以外的目录

| 目录 | 与运行的关系 |
|---|---|
| [web](../../web) | 独立发布的 Web Core 外壳、Web SDK 和 Kit 运行时，以及生成类型声明的入口 |
| [kernel](../../kernel/README.md) | 内核的出厂配置目录：模型、Harness、Sandbox、权限预设和内核处理器的工具定义，构建时内嵌进 Host |
| [plugins](../../plugins/README.md) | 两个独立领域 ZIP 的源定义、处理器、页面、安装资源和默认选择 |
| [sdk/domain](../../sdk/domain/package.json) | 领域构建 CLI、处理器引导和 Web 构建配置；发版时纳入 Schema、Host 能力快照和生成的 Web 类型 |
| [crates/adapters/runtime](../../crates/adapters/runtime) | 适配器使用的 worker 资产：HTTP/MCP 等接入的 tool-worker.mjs，领域处理器引导模块 domain-worker.mjs |
| [schemas](../../schemas/README.md) | 数据形状及协议合同 |
| [sql](../../sql/README.md) | 当前数据库基线和结构 |
| [permissions](../../permissions/README.md) | 实际权限后端资产 |
| [tests](../../tests/README.md) | 跨进程合同、原生协议探针、测试镜像配方和共享支持 |
| [scripts](../../scripts/README.md) | 开发、检查、平台安装与发布入口 |

## 按问题定位

“谁有权执行”先看 core；“Docker 实际执行了什么”看 adapters；“请求进入了哪个项目”看 host；“这个配置结构是否合法”看 domain 和 Schema。不要从文件名的相似性推断责任。

先跟踪[完整调用链](execution-flows.md)，再展开相关专题。全量文件表在每个包的 files.md，概览不承担逐文件复述。
