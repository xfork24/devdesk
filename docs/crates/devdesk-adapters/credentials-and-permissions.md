# 凭据与权限后端

本页说明如何把 `devdesk-core` 选定的凭据引用与双层权限规则落实到系统钥匙串、容器挂载与进程约束。安全边界见[安全设计](../../design/security.md)；macOS 签名与钥匙串授权操作细节见[macOS Host 签名与钥匙串](signing-and-keychain.md)。

## 1. 凭据存储与认证路径

| 模块 | 核心职责与平台约束 |
|---|---|
| [credentials.rs](../../../crates/adapters/src/security/credentials.rs) | `CredentialVault` 与 `ports::CredentialCandidates` 实现：按数据集、Harness 与服务商隔离命名空间（绑定键格式 `credentials.{harness}.{provider}`，兼容既有 DSH 绑定）。Linux 使用 Secret Service，macOS 委派给 `credentials_macos.rs` |
| [credentials_macos.rs](../../../crates/adapters/src/security/credentials_macos.rs) | 使用 macOS Security Framework 直接操作钥匙串，校验当前 Host 的代码签名标识（`dev.devdesk.host`）与允许的账户范围，后台读写与用户交互授权之间用进程内互斥锁隔离 |
| [codex_auth.rs](../../../crates/adapters/src/runtime/codex_auth.rs) | 管理数据集私有的 Codex OAuth 认证材料与刷新状态 |
| [claude_auth.rs](../../../crates/adapters/src/runtime/claude_auth.rs) | 在执行镜像内运行官方 `claude auth login`，转交授权地址和授权码。凭据文件由 CLI 写入和刷新，按账户存放，会话只冻结 `claude-code:<摘要>` 引用 |

后台读写期间禁用系统授权弹窗。遇到未授权条目时立即返回认证错误，由用户通过设置页或 CLI（`--authorize-credential`）授权。

集群角色不使用钥匙串，凭据写在权限为 `0600` 的部署配置里，见[部署](../../runtime/deployment.md)。

## 2. 权限编译与平台资产

- **[permission_profiles.rs](../../../crates/adapters/src/security/permission_profiles.rs)**：解析版本化 Permission Profile 与后端合同，校验冻结权限资产版本与历史测试合同兼容性。
- **[permissions.rs](../../../crates/adapters/src/security/permissions.rs)**：结合 [permissions/](../../../permissions/README.md) 中的平台资产（如 Linux AppArmor 配置、DSH `bwrap-runner.sh`、Pi/mcode/ZCode/Claude Code 权限桥脚本）编译出实际容器挂载、路径规则、网络开关与进程限制。

### 不变量

1. **无法落实就拒绝启动**：当前操作系统或所选 Harness 后端不能完整落实某条规则时（例如 Pi 的工具级网络隔离、缺少 Linux AppArmor 资产），拒绝启动，不忽略该规则。
2. **双层独立约束**：Harness 层权限与 Sandbox 容器权限各自生效。Shell 权限要求两层均为 Full Access 且显式信任容器内进程。
3. **路径与符号链接守卫**：宿主机挂载和路径访问都做规范化与 `reject_symlink` 校验。

相关验证：[permissions.rs](../../../crates/adapters/tests/permissions.rs)、[permission_profiles.rs](../../../crates/adapters/tests/permission_profiles.rs)、[credential_updates.rs](../../../crates/adapters/tests/credential_updates.rs) 与 [credentials_macos.rs](../../../crates/adapters/src/security/credentials_macos.rs) 内联测试。
