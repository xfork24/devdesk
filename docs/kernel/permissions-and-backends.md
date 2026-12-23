# 权限预设与执行后端

DevDesk 的运行时权限由“便携声明层”和“底层执行后端层”两部分构成，分别存放在 `kernel/core/permissions/profiles/` 与 `permissions/backends/` 中。两层严格分离：前者表达与具体供应商解耦的访问策略，后者负责将冻结策略编译并落实到具体 Harness 与容器沙箱。

## 1. 职责划分

| 层次 | 仓库路径 | 校验 Schema | 核心职责 |
|---|---|---|---|
| **权限预设（Profile）** | `kernel/core/permissions/profiles/` | `schemas/permission-profile.schema.json` | 声明不可变 v2 权限策略，按 `target_kind` 分为 `harness`（必填 `filesystem`、`network`、`tools`、`approval`，可选 `platform`、`tool_refs`）与 `sandbox`（仅接受 `filesystem`、`network`）。运行时由 Host 二进制直接提供，RPC 来源标识为 `builtin://permission-presets` |
| **执行后端（Backends）** | `permissions/backends/` | `schemas/permission-backend.schema.json` | `manifest.json` 登记 8 个固定执行后端、版本/平台及 12 个不可变资产文件的 SHA-256 摘要，负责将冻结的两层权限策略翻译为原生参数、插件、Hook、seccomp 与 AppArmor 边界 |
| **上游安全基线** | `permissions/backends/docker/upstream/` | — | 保留 Moby seccomp 默认基线（`moby-default.json`，commit `4b8214fc4971e06172938a1f1554ccff6647ee80`）与 `LICENSE.moby`，以及 AppArmor 上游来源说明（Moby `profiles/apparmor v0.3.0`） |

核心运行规则：

- **两层独立绑定**：Harness 权限与 Sandbox 权限分别通过不可变修订绑定到具体 Harness/Sandbox 资源修订；未显式覆写时追随目标默认绑定（内置默认为 `builtin-permission-harness-full-access:2` 与 `builtin-permission-sandbox-full-access:2`）。
- **只接受 v2 策略**：项目级或步骤级显式选择的 Profile 替换同层默认绑定，执行启动时冻结实际目标、挂载与两层策略，完整策略只在内存中生成，不持久化展开闭包。
- **无法落实即拒绝**：Harness 层不支持 `network.allowlist`（返回 `permission_unsupported`）；Sandbox 层的 allowlist 只接受精确 HTTPS 源，由隔离网络中的出站中继放行；Sandbox 禁网会阻断模型连接（返回 `permission_conflict`），需要模型联网而工具禁网时必须在支持该能力的 Harness 层配置；Docker 不识别工具名，工具白/黑名单仅允许配置在 Harness 层。

内置默认绑定是全权限，内置预设都不关闭工具网络。软件包中的规划、评审和产品验收采用只读预设，编写测试与实现采用全权限预设。Worker 接在隔离的 Docker 网络上，出站只放行模型服务、宿主工具桥和授权的 HTTPS 源。配置了工具禁网时，Codex 在容器临时目录使用同一镜像的原生启动器，工具无法读取 `/state`。DSH 仅开放隔离的 Bash 和用户问答，宿主工具仍需逐项授权。无法分别限制普通工具和模型连接的 Harness 将拒绝该预设。

## 2. 8 个执行后端一览

以下信息与 `permissions/backends/manifest.json`（`schema_version: 1`）完全一致：

| 后端 ID | `provider` | 固定版本 / 平台 | 关联资产（`permissions/backends/`） | 执行落点与约束机制 |
|---|---|---|---|---|
| `docker-default-v1` | `docker` | `linux/aarch64`, `linux/x86_64` | （无额外文件） | Docker 默认 seccomp/AppArmor（`nested_sandbox: false`），提供非特权普通用户、独立命名空间与冻结挂载；不挂载宿主 HOME 或 Docker socket |
| `docker-nested-v1` | `docker` | `linux/aarch64`, `linux/x86_64` | `docker/seccomp/nested-v1.json`<br>`docker/apparmor/devdesk-harness-v1.apparmor` | 启用嵌套沙箱（`nested_sandbox: true`），加载专用 seccomp 策略；启用 AppArmor 的 Linux 宿主需安装命名策略 `devdesk-harness-v1` |
| `dsh-native-v1` | `dsh` | `0.2.2-rc.1` | `dsh/tool-policy.mjs`<br>`dsh/bwrap-runner.sh`<br>`dsh/package.json` | 结合 DSH 原生 permission preset、sandbox-policy、approval 与只读冻结策略扩展（`tool-policy.mjs`）；受限工具禁网经 `bwrap-runner.sh` 在 `bwrap --unshare-net` 下运行，且要求非 `full_access` 文件模式并限定 `bash`/`ask_user_question` |
| `codex-native-v1` | `codex` | `0.167.0` | （无额外文件） | 全权限走 App Server `externalSandbox`；受限文件或禁网配置走原生命名权限 profile（`namedProfile`）；固定版本无通用工具白名单接口 |
| `pi-extension-v1` | `pi` | `1.6.0` | `pi/tool-policy.js` | 由受管扩展读取冻结策略强制执行文件范围、工具名单与人工审批；Shell 仅在两层均为 Full Access 时允许；当前不支持工具级禁网 |
| `opencode-plugin-v1` | `opencode` | `2.4.1` | `acp/tool-policy.mjs`<br>`opencode/plugin.mjs` | 私有插件与共享 ACP 策略模块配合只读挂载执行冻结工具与文件规则，宿主 MCP 工具走 core 会话/轮次授权；不支持工具级禁网 |
| `mcode-hooks-v1` | `mcode` | `0.7.9` | `acp/tool-policy.mjs` | 通过冻结的 `PreToolUse` Hook 配合共享 ACP 策略模块和只读挂载执行工具与文件边界，宿主 MCP 工具走 core 授权；不支持工具级禁网 |
| `zcode-hooks-v1` | `zcode` | `3.18.2-48` | `zcode/bridge.mjs`<br>`zcode/tool-policy.mjs` | 通过桥接与策略模块配合冻结挂载及宿主 MCP 授权执行工具与文件边界；不支持工具级禁网 |

> `permissions/backends/manifest.json` 共锁定 **12 个不可变资产文件**的 SHA-256：除上表 8 个后端直接引用的 10 个运行资产外，还包括 `docker/upstream/LICENSE.moby` 与 `docker/upstream/moby-default.json` 两个上游基线文件。任何对内核策略内容的实质变更必须发布新后端版本，不得原地覆盖旧执行记录引用的资产。

## 3. 编译期嵌入与运行时防漂移

`crates/adapters/src/security/permissions.rs` 在编译阶段使用 `include_str!` / `include_bytes!` 将 `permissions/backends/manifest.json` 与全部运行资产直接编入 `devdesk-host` 二进制，无需在运行环境中携带源码目录：

- 参与摘要核对的嵌入资产：`docker/seccomp/nested-v1.json`、`docker/apparmor/devdesk-harness-v1.apparmor`（导出为 `LINUX_APPARMOR_POLICY`）、`dsh/bwrap-runner.sh`、`dsh/tool-policy.mjs`、`pi/tool-policy.js`、`acp/tool-policy.mjs`、`opencode/plugin.mjs`、`zcode/bridge.mjs`、`zcode/tool-policy.mjs`。`dsh/package.json` 随 DSH 镜像配方嵌入，不在此核对列表。
- 每次调用 `compile_resolved_permissions()` 生成 `ExecutionPermissions`（`compiler_version: "permission-compiler/v2"`）时，Host 会核对上述资产的 SHA-256 与内嵌 `manifest.json` 是否一致；若出现漂移立即返回 `permission_asset_mismatch` 并拒绝执行。
- 当非 ACP 且非 Pi 的 Harness（即 Codex 或 DSH）处于受限文件模式或工具禁网模式时，编译器自动将沙箱后端由 `docker-default-v1` 切换为 `docker-nested-v1` 并开启 `nested_sandbox: true`。

## 4. Linux AppArmor 策略安装

启用 AppArmor 的 Linux Docker 宿主在运行 `docker-nested-v1` 前，需安装命名策略 `devdesk-harness-v1`（写入 `/etc/apparmor.d/devdesk-harness-v1`，不修改 Docker 默认策略 `docker-default`、daemon 配置或现有容器）。

### 源码仓库方式

```bash
./scripts/platform/linux/install-linux-sandbox-policy.sh --check
sudo ./scripts/platform/linux/install-linux-sandbox-policy.sh --install
./scripts/check/doctor.sh --permission-backend docker-nested-v1
```

### 发布版二进制方式

`crates/host/src/main.rs` 将安装脚本与 `LINUX_APPARMOR_POLICY` 一并嵌入二进制，部署环境可直接调用 `devdesk-host` 子命令：

```bash
devdesk-host sandbox-policy --print
devdesk-host sandbox-policy --check
sudo devdesk-host sandbox-policy --install
```

安装器会拒绝 `/etc/apparmor.d/devdesk-harness-v1` 为符号链接，并在已有策略内容与当前版本不一致时中止覆盖，要求显式审查或升级后端版本。

## 5. 离线校验

无需凭据、Docker 或模型即可完整校验权限预设、后端清单与全部 12 个不可变资产摘要：

```bash
./scripts/check/check-permissions.sh
```

该脚本由 `scripts/check/check-permissions.py` 执行，验证以下内容：

1. `permissions/backends/manifest.json` 声明的每个文件均为普通文件（非符号链接），且字节 SHA-256 与清单完全匹配；
2. 每个后端引用的 `assets` 均已在清单顶层 `assets` 表中登记；
3. `kernel/core` 与 `plugins/software-development/catalog` 中的全部 `permission_profile` 修订无重复，必填/可选策略字段与枚举值合法；
4. 所有预设与后端清单均通过本地离线 Draft 2020-12 JSON Schema（`permission-profile.schema.json`、`permission-backend.schema.json`）校验。

## 相关文档

- [安全与权限模型](../design/security.md)
- [通用内核目录清单](core-catalog.md)
- [凭据与权限适配器实现](../crates/devdesk-adapters/factory-and-configuration.md)
