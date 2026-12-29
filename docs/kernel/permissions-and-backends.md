# 权限预设与执行后端

开发 Host 的运行时权限分两层。`kernel/core/permissions/profiles/` 保存与供应商无关的权限预设，`permissions/backends/` 保存把冻结策略落实到具体 Harness 与容器沙箱的执行后端。集群运行时不启动 Harness，也不使用这些后端，它的授权见[能力绑定](../runtime/capabilities.md)。

## 1. 职责划分

| 层次 | 仓库路径 | 校验 Schema | 内容 |
|---|---|---|---|
| 权限预设（Profile） | `kernel/core/permissions/profiles/` | `schemas/permission-profile.schema.json` | v2 权限策略，按 `target_kind` 分为 `harness`（必填 `filesystem`、`network`、`tools`、`approval`，可选 `platform`、`tool_refs`）与 `sandbox`（仅接受 `filesystem`、`network`）。由 Host 二进制直接提供，RPC 来源标识为 `builtin://permission-presets` |
| 执行后端（Backends） | `permissions/backends/` | `schemas/permission-backend.schema.json` | `manifest.json` 登记 8 个执行后端的版本或平台，以及 12 个资产文件的 SHA-256。后端把冻结策略翻译为原生参数、插件、Hook、seccomp 与 AppArmor。`releases.json` 记录每次发布过的资产摘要与权限合同摘要 |
| 上游安全基线 | `permissions/backends/docker/upstream/` | — | 保留 Moby seccomp 默认基线（`moby-default.json`，commit `4b8214fc4971e06172938a1f1554ccff6647ee80`）与 `LICENSE.moby`，以及 AppArmor 上游来源说明（Moby `profiles/apparmor v0.3.0`） |

运行规则：

- Harness 权限与 Sandbox 权限分别绑定到具体的 Harness 与 Sandbox 修订。没有显式覆写时使用目标的默认绑定，内置默认为 `builtin-permission-harness-full-access:2` 与 `builtin-permission-sandbox-full-access:2`。
- 只接受 v2 策略。项目级或步骤级选择的 Profile 替换同层默认绑定。执行启动时冻结实际目标、挂载与两层策略，完整策略只在内存中生成，不持久化。
- 无法落实的策略会被拒绝：
  - Harness 层不支持 `network.allowlist`，返回 `permission_unsupported`。
  - Sandbox 层的 allowlist 只接受精确 HTTPS 源，由隔离网络中的出站中继放行。
  - Sandbox 禁网会阻断模型连接，返回 `permission_conflict`。需要模型联网而工具禁网时，在支持该能力的 Harness 层配置。
  - Docker 不识别工具名，工具名单只能配置在 Harness 层。

内置默认是全权限，内置预设都不关闭工具网络。软件开发包的规划、评审和产品验收采用只读预设，编写测试与实现采用全权限预设。

Worker 接在隔离的 Docker 网络上，出站只放行模型服务、宿主工具桥和授权的 HTTPS 源。配置工具禁网时，Codex 在容器临时目录使用同一镜像的原生启动器，工具无法读取 `/state`。DSH 只开放隔离的 Bash 和用户问答，宿主工具仍需逐项授权。无法分别限制普通工具和模型连接的 Harness 会拒绝该预设。

## 2. 执行后端（8 个）

版本与资产以 [`permissions/backends/manifest.json`](../../permissions/backends/manifest.json) 为准。

| 后端 ID | `provider` | 固定版本 / 平台 | 关联资产（`permissions/backends/`） | 执行落点与约束机制 |
|---|---|---|---|---|
| `docker-default-v1` | `docker` | `linux/aarch64`, `linux/x86_64` | （无额外文件） | Docker 默认 seccomp/AppArmor（`nested_sandbox: false`），提供非特权普通用户、独立命名空间与冻结挂载；不挂载宿主 HOME 或 Docker socket |
| `docker-nested-v2` | `docker` | `linux/aarch64`, `linux/x86_64` | `docker/seccomp/nested-v1.json`<br>`docker/apparmor/devdesk-harness-v2.apparmor` | 启用嵌套沙箱（`nested_sandbox: true`），加载专用 seccomp 策略；启用 AppArmor 的 Linux 宿主需安装命名策略 `devdesk-harness-v2` |
| `dsh-native-v1` | `dsh` | `0.2.2-rc.1` | `dsh/tool-policy.mjs`<br>`dsh/bwrap-runner.sh`<br>`dsh/package.json` | 结合 DSH 原生 permission preset、sandbox-policy、approval 与只读冻结策略扩展（`tool-policy.mjs`）；受限工具禁网经 `bwrap-runner.sh` 在 `bwrap --unshare-net` 下运行，且要求非 `full_access` 文件模式并限定 `bash`/`ask_user_question` |
| `codex-native-v1` | `codex` | `0.167.0` | （无额外文件） | 全权限走 App Server `externalSandbox`；受限文件或禁网配置走原生命名权限 profile（`namedProfile`）；固定版本无通用工具白名单接口 |
| `pi-extension-v1` | `pi` | `1.6.0` | `pi/tool-policy.js` | 由受管扩展读取冻结策略强制执行文件范围、工具名单与人工审批；Shell 仅在两层均为 Full Access 时允许；当前不支持工具级禁网 |
| `opencode-plugin-v1` | `opencode` | `2.4.1` | `acp/tool-policy.mjs`<br>`opencode/plugin.mjs` | 私有插件与共享 ACP 策略模块配合只读挂载执行冻结工具与文件规则，宿主 MCP 工具走 core 会话/轮次授权；不支持工具级禁网 |
| `mcode-hooks-v1` | `mcode` | `0.7.9` | `acp/tool-policy.mjs` | 通过冻结的 `PreToolUse` Hook 配合共享 ACP 策略模块和只读挂载执行工具与文件边界，宿主 MCP 工具走 core 授权；不支持工具级禁网 |
| `zcode-hooks-v1` | `zcode` | `3.18.2-48` | `zcode/bridge.mjs`<br>`zcode/tool-policy.mjs` | 通过桥接与策略模块配合冻结挂载及宿主 MCP 授权执行工具与文件边界；不支持工具级禁网 |
| `claude-code-hooks-v1` | `claude_code` | `2.1.358` | `acp/tool-policy.mjs`<br>`claude/hook.mjs` | 启动参数内联的 `PreToolUse` 钩子复用共享 ACP 策略模块，逐次检查工具与文件边界，未取得装载证据就拒绝启动；平台工具走 core 授权；不支持工具级禁网 |

清单锁定 13 个文件的 SHA-256：上表引用的 11 个运行资产，以及 `docker/upstream/LICENSE.moby` 与 `docker/upstream/moby-default.json` 两个上游基线文件。

改动策略资产文件、后端能力说明或 `manifest.json` 时，在 `releases.json` 最前面加一条新记录，并保留旧记录。已冻结旧合同的流程按登记的摘要核对，不按当前定义文本重算。修改 seccomp 或 AppArmor 策略内容时，还要发布新的后端版本。

## 3. 编译期嵌入与运行时防漂移

`manifest.json` 与运行资产通过 `include_str!` / `include_bytes!` 编入 `devdesk-host`，运行环境不需要源码目录。实现见 [`permissions.rs`](../../crates/adapters/src/security/permissions.rs)。

- 参与摘要核对的资产：`docker/seccomp/nested-v1.json`、`docker/apparmor/devdesk-harness-v2.apparmor`（导出为 `LINUX_APPARMOR_POLICY`）、`dsh/bwrap-runner.sh`、`dsh/tool-policy.mjs`、`pi/tool-policy.js`、`acp/tool-policy.mjs`、`opencode/plugin.mjs`、`zcode/bridge.mjs`、`zcode/tool-policy.mjs`、`claude/hook.mjs`。`dsh/package.json` 随 DSH 镜像配方嵌入，不在此核对列表。
- 每次编译执行权限（`compile_resolved_permissions()`，`compiler_version: "permission-compiler/v2"`）时核对上述资产与内嵌清单，不一致则返回 `permission_asset_mismatch` 并拒绝执行。
- Codex 或 DSH 处于受限文件模式或工具禁网时，编译器把沙箱后端从 `docker-default-v1` 换为 `docker-nested-v2`，并开启 `nested_sandbox: true`。

## 4. Linux AppArmor 策略安装

启用 AppArmor 的 Linux Docker 宿主在运行 `docker-nested-v2` 前，需安装命名策略 `devdesk-harness-v2`（写入 `/etc/apparmor.d/devdesk-harness-v2`，不修改 Docker 默认策略 `docker-default`、daemon 配置或现有容器）。

### 源码仓库方式

```bash
./scripts/platform/linux/install-linux-sandbox-policy.sh --check
sudo ./scripts/platform/linux/install-linux-sandbox-policy.sh --install
./scripts/check/doctor.sh --permission-backend docker-nested-v2
```

### 发布版二进制方式

安装脚本与策略已嵌入二进制，部署环境可直接调用子命令：

```bash
devdesk-host sandbox-policy --print
devdesk-host sandbox-policy --check
sudo devdesk-host sandbox-policy --install
```

目标路径是符号链接，或已有策略与当前版本不一致时，安装器中止，不覆盖原文件。

## 5. 离线校验

```bash
python3 -m pip install -r scripts/check/requirements.txt
./scripts/check/check-permissions.sh
```

脚本不需要凭据、Docker 或模型，检查以下内容：

1. 清单登记的每个文件都是普通文件，SHA-256 一致。
2. 每个后端引用的资产都已在清单中登记。
3. `kernel/core` 与软件开发包目录中的 `permission_profile` 修订没有重复，策略字段与枚举值合法。
4. 预设与后端清单通过 `permission-profile.schema.json` 与 `permission-backend.schema.json` 校验。

## 相关文档

- [安全与权限模型](../design/security.md)
- [通用内核目录清单](core-catalog.md)
- [凭据与权限适配器实现](../crates/devdesk-adapters/factory-and-configuration.md)
