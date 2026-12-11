# 内核资源目录（`kernel/`）与权限后端

`kernel/` 保存随 Host 编译打包的内置配置目录，分为通用内核目录 `kernel/core/` 与软件工程扩展目录 `kernel/engineering/` 两套独立包；`permissions/backends/` 则保存各 Harness 与容器沙箱的底层执行后端资产。

## 1. `kernel/` 与领域包（`plugins/`）的分工

DevDesk 采用“通用内核 + 可选扩展组 + 运行时领域 ZIP”的三层供给模型：

| 目录 | 归属与前缀 | 装配方式 | 可用范围 |
|---|---|---|---|
| `kernel/core/` | 通用内核，标识前缀 `builtin-` | 由 `crates/adapters/build.rs` 编译嵌入 `TEMPLATE_FILES`，Host 启动时通过 `factory_bundle::initialize()` 全局安装一次 | 所有项目与空领域始终可用 |
| `kernel/engineering/` | 工程扩展，标识前缀 `engineering-` | `crates/engineering/build.rs` 嵌入 `ENGINEERING_FILES`，由 `devdesk_engineering::configuration_bundle()` 解码并随工程扩展注册 | 按领域包在 `requires.extensions` 中声明的扩展组向项目开放 |
| `plugins/<id>/` | 独立领域包，标识前缀 `{id}.` | 经 `@devdesk/domain-sdk` 校验打包为独立 ZIP，在 Host 运行时导入并激活 | 仅在对应领域包激活后对其所属项目可用 |
| `permissions/backends/` | 执行后端与内核安全策略 | 由 `crates/adapters/src/security/permissions.rs` 编译嵌入并在编译策略前校验 SHA-256 | 运行时随 Harness 与 Docker 沙箱自动匹配 |

`kernel/core/` 只承载领域无关的底层运行定义（模型、模型服务、模型目录、Harness、Sandbox、权限预设、通用平台工具、原生工具占位）以及空领域自检所需的最小管理套件；任何具体行业词汇、业务对象与交付流程均放在独立领域 ZIP 中。

## 2. 编译期校验与嵌入链路

`adapters` 与 `engineering` 各有一个构建脚本，分别校验和嵌入自己的出厂目录。两者都监听相应目录与共用 `schemas/` 的变化。 [内核构建脚本](../../crates/adapters/build.rs) · [工程构建脚本](../../crates/engineering/build.rs)

```mermaid
flowchart LR
  Core["kernel/core/"] --> CoreBuild["crates/adapters/build.rs"]
  Eng["kernel/engineering/"] --> EngBuild["crates/engineering/build.rs"]
  Schemas["schemas/"] --> CoreBuild
  Schemas --> EngBuild
  CoreBuild -->|"清单与源定义校验"| Gen1["OUT_DIR/template_files.rs (TEMPLATE_FILES)"]
  EngBuild -->|"清单与源定义校验"| Gen2["OUT_DIR/engineering_files.rs (ENGINEERING_FILES)"]
  Gen1 --> Init["factory_bundle::initialize() → 全局配置目录"]
  Gen2 --> Gate["devdesk_engineering::register() → 按 requires.extensions 门控装配"]
```

具体流程如下：

1. **Manifest 与源定义校验**：`read_catalog()` 读取目录中的 `manifest.json`，先用 `schemas/template-manifest.schema.json` 校验清单结构，再依次读取 `defaults`、`usage_index` 以及 `types` 下列出的每一个源定义文件，并用 `schemas/source-definition.schema.json` 校验每一条源记录，同时断言 `source["type"]` 与清单分类一致。
2. **`*_file` 正文收集**：若源定义 `data` 对象中存在以 `_file` 结尾的字段（指向同级或相对路径正文文件），构建脚本一并读取并写入静态表；运行时 `factory_bundle::read_bundle()` 将 `*_file` 内联为去掉后缀的字段，并把所有源文本、默认值和引用索引纳入内容哈希计算。
3. **两套独立静态表**：
   - `TEMPLATE_FILES` 供 `factory_bundle::initialize()` 使用，通过 `OnceLock` 保证只安装一次，同时注册驱动能力表（`install_driver_capabilities`）并写入内置配置包（`install_configuration_bundle`）。
   - `ENGINEERING_FILES` 由 `configuration_bundle()` 惰性解码，随 `devdesk_engineering::register()` 注册。领域包装载时按 `requires.extensions` 与处理器归属筛选并并入可见源目录。 [注册入口](../../crates/engineering/src/lib.rs#L1158) · [领域包源装配](../../crates/adapters/src/domain_packages/package.rs#L713)
4. **出厂默认快捷读取**：`factory_bundle.rs` 同时提供 `packaged_harness()`、`packaged_runtime()` 与 `packaged_permission_presets()`，使 Host 在尚未初始化项目数据集之前也能直接读取内置 Harness、默认执行配方和权限预设。通用工作区扩展的工具源由 `CoreWorkspaceExtension::configuration_bundle()` 提供，随通用适配器注册。 [内核配置读取](../../crates/adapters/src/configuration/factory_bundle.rs) · [通用工作区工具源](../../crates/adapters/src/extensions/core_workspace.rs#L253)

## 3. 校验与维护命令

修改 `kernel/`、`permissions/` 或 `schemas/` 后，使用以下命令完成离线校验与引用索引同步：

| 命令 | 检查范围 |
|---|---|
| `./scripts/check/check-defaults.sh` | 校验 `kernel/core`、`kernel/engineering` 及内置插件目录的命名空间归属、修订唯一性、引用闭合与未收录孤立文件 |
| `./scripts/check/check-permissions.sh` | 校验 `permissions/backends/manifest.json` 全部 12 个资产的 SHA-256 摘要，并用 Draft 2020-12 JSON Schema 校验全部内置权限预设与后端清单 |
| `python3 scripts/check/configuration_usage.py` | 调用 SDK 统一的 `usage-index.mjs` 核对 `kernel/core/reference-usage.json` 与 `kernel/engineering/reference-usage.json` 是否最新（传 `--write` 可刷新） |
| `cargo test -p devdesk-adapters --test schema_contracts --locked` | 在 Rust 侧回归验证所有内嵌配置、工具、权限与 Schema 契约 |

## 4. 文档导航

### 本目录

- [通用内核目录清单（`core-catalog.md`）](core-catalog.md)：`kernel/core/`（`core-v5`）全部 15 类、94 条源定义与 `defaults.json` 完整索引。
- [工程扩展目录清单（`engineering-catalog.md`）](engineering-catalog.md)：`kernel/engineering/`（`engineering-v1`）全部 8 条工程工具、扩展组描述符、钩子与门控机制。
- [权限预设与执行后端（`permissions-and-backends.md`）](permissions-and-backends.md)：`kernel/core/permissions/profiles/` 与 `permissions/backends/` 的职责划分、8 个执行后端及 Linux AppArmor 策略安装。

### 相关设计及源码文档

- [配置源与冻结机制](../design/configuration.md)
- [适配器出厂资源与配置加载](../crates/devdesk-adapters/factory-and-configuration.md)
- [工程扩展模块总览](../crates/devdesk-engineering/overview.md)
- [安全与权限设计](../design/security.md)
- [工具与原语参考](../design/reference/tools-and-primitives.md)
