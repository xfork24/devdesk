# Permission 权限与执行后端

Permission 是不可变修订的文件、网络和工具访问策略，分别绑定 Harness 和 Sandbox。预设位于 `kernel/core/permissions/profiles`；固定供应商和内核执行器位于 `backends/`，manifest 记录版本、平台、来源和摘要。

## 版本化 profile 与运行时绑定

基础组件中的 Permission 使用 v2 JSON。Harness profile 必须声明 `filesystem`、`network`、`tools`、`approval`；Sandbox profile 只接受 `filesystem`、`network`。示例见 `../kernel/core/permissions/profiles/builtin-permission-harness-read-only-v2.json`，Schema 为 `schemas/permission-profile.schema.json`。文件导入与 UI 编辑共用同一规范化与校验入口。

UI 保存追加权限修订，原绑定保持不变。“应用到该目标版本”将确切 Harness/Sandbox 资源修订绑定到所选 profile。绑定也保存不可变修订和执行合同，并以 CAS 更新活动分配；可再次选择旧 profile 实现回退。新目标没有自动全权限绑定，需要显式配置。目标的配置修订、供应商版本、镜像身份和平台分别核验。

项目选择 Sandbox 及可选的 Harness/Sandbox Profile，Workflow 步骤可直接选择 Profile；显式选择替换同层默认绑定。Agent 和 Capability 不保存权限。执行固定实际目标和 Profile，恢复按原源修订重建。

核心预设从 Host 二进制直接读取，RPC 用 `builtin://permission-presets` 标识该来源。`permission.source.browse` 与 `permission.source.select` 指定自定义来源，选择在重启后保留。`permission.profile.reload` 重新读取预设。Permission 页面支持导入、导出权限文件，并显示当前与历史来源。导入只追加新的权限修订，同一修订内容冲突、同版本不同 ID、缺少前序或非法字段均整批拒绝。活动绑定可通过“应用到该目标版本”修改。

绑定预检检查目标兼容性，实际生效范围直接从两层 Profile 推导。正式执行会核验真实挂载并冻结策略，客户端预览不构成写入权限。规则无法由目标执行后端落实时返回 `permission_unsupported`；若 v2 受限 Profile 的 `on_request` 策略无法确保权限不超出声明上限，将在启动前拒绝。

## 当前默认与授权范围

系统只接受 v2 完整 profile。内置 Harness 与 Docker Sandbox 的活动默认绑定分别使用 `builtin-permission-harness-full-access:2` 与 `builtin-permission-sandbox-full-access:2`；未显式选 Profile 时追随目标默认绑定。新目标可以直接选 Profile，也可以先设置默认绑定。

全权限允许供应商原生工具在容器内运行，无需审批。Docker 提供普通用户、非特权、独立命名空间和授权挂载；宿主 HOME、Docker socket 与未授权目录不挂载。工程阶段的工作树、测试目录与只读 Review 视图由 Profile 推导的冻结范围限制。

所有执行均直接从所选 Profile 或目标默认绑定解析两层权限，完整策略仅在内存中实时合成，不持久化展开结果。Profile 采用统一的配置源包装格式，身份与修订仅在外层声明一次；Harness 策略可包含平台操作权限及宿主管理工具的精确 `tool_refs`。

工具网络与模型连接分别处理：Sandbox 禁网会影响模型连接；需要模型联网而工具禁网时，在 Harness profile 上设置禁网并选择支持该限制的执行器。

Harness 层的网络 allowlist 返回 `permission_unsupported`。Sandbox 层的 allowlist 只接受精确 HTTPS 源，由隔离网络中的出站中继放行。DSH 工具禁网要求受限文件模式，限定工具名单时只能包含 `bash` 与 `ask_user_question`；文件 FullAccess 会跳过其原生沙箱，因此不能声称 wrapper 仍然生效。Docker 不理解工具名，工具规则应绑定 Harness。

DSH 原生 `workspace-write` 始终允许会话 cwd 写入；`scoped` 中比 ExecutionScope 挂载更窄的写规则在预检时拒绝。限定测试写目录、实施阶段只读测试目录由冻结挂载落实。需要任意 worktree 子目录规则时，当前可使用 Codex 原生命名权限 profile。

`backends/releases.json` 逐版登记发布过的检查文件和权限合同摘要。已冻结的流程按登记的内容核对，改动检查文件、能力说明或 manifest 时在最前面加一条，不改旧记录。

## 后端与平台

Codex 0.167.0 全权限使用 App Server externalSandbox；受限配置使用原生命名权限 profile。DSH 0.2.2-rc.1 使用原生 permission preset、sandbox-policy 和 approval；额外的工具过滤器读取同一份只读冻结策略。Pi 1.6.0 用受管扩展执行冻结文件范围、工具名单与人工审批。Pi Shell 只在两层均为 Full Access 且允许容器信任时执行。受限执行使用文件工具及 Docker 冻结挂载，Pi 工具级禁网当前不可用。只读工具是 `read`、`ls` 和 `grep`，三者的路径范围相同；不提供 `find`，它依赖的 `fd` 不在镜像里，会联网下载。

OpenCode 2.4.1 使用私有 v2 插件，mcode 0.7.9 使用冻结的 `PreToolUse` Hook，ZCode 3.18.2 使用桥接与策略模块。三者在只读挂载下执行冻结工具和文件规则。宿主 MCP 工具使用 core 对会话和轮次生效的授权。工具级禁网配置不适用于这三个驱动。

`docker-default-v1` 使用 Docker 默认 seccomp/AppArmor，无需安装专用嵌套策略。`docker-nested-v2` 使用 `docker/seccomp/nested-v1.json`；启用 AppArmor 的 Linux 宿主还需安装命名 profile：

```bash
./scripts/platform/linux/install-linux-sandbox-policy.sh --check
sudo ./scripts/platform/linux/install-linux-sandbox-policy.sh --install
./scripts/check/doctor.sh --permission-backend docker-nested-v2
```

发布版 Host 内置运行资产。安装发布版时使用 [Host 的策略命令](../docs/design/run-binary.md#linux-权限策略)。

v2 只在 Bubblewrap 切换根目录的两步之间允许将容器原有的 `/oldroot/proc/` 递归绑定到临时根的 `/proc/`，供文件描述符寻址。工具仍使用独立的空 `/proc`。旧版 v1 的文件和历史授权继续保留。

安装器核对并加载 `devdesk-harness-v2`，同时保留 Docker 默认策略。Moby 上游基线与许可证位于 `docker/upstream/`。修改内核安全策略（seccomp/AppArmor）时必须发布新的后端版本，严禁覆盖既有运行引用的资产；每次改动策略资产文件、后端能力说明或 `manifest.json`，都须按上节规则在 `backends/releases.json` 头部追加一条新记录并保留历史条目。

## 构建与校验

```bash
./scripts/check/check-permissions.sh
```

执行 Dockerfile 由选定 Harness 与 Sandbox 源组合生成，准备使用独立的临时构建目录；不从仓库根目录复制上下文。可在 Web 中准备所选运行环境，或用 `python3 tests/entrypoints/native_acceptance.py --docker-only --prepare` 准备并执行专用协议验收。新镜像以新的不可变 image ID 登记；已有冻结镜像继续使用原身份。运行包携带 `permissions/` 和相关 Schema，运行时策略也编译嵌入 Host，无需源码目录。

实施与平台证据见 [执行报告](../docs/plans/permission-standardization/EXECUTION.md)。
