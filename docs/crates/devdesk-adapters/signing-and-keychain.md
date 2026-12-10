# macOS Host 签名与钥匙串

签名标识为 `dev.devdesk.host` 的 `devdesk-host` 可执行文件直接通过 macOS Security Framework 操作钥匙串，发布包不再依赖单独的凭据助手二进制。服务名与账户名保持既有命名规范，数据库中的不透明凭据引用继续指向对应钥匙串条目。

## 1. 源码构建与稳定签名身份

首次在 macOS 本机开发构建前，可准备并导入本地 DevDesk 签名身份：

```bash
./scripts/platform/macos/setup-macos-signing.sh --prepare
./scripts/platform/macos/setup-macos-signing.sh --import
./scripts/dev/build.sh
```

- 已有证书时可通过 `DEVDESK_CODESIGN_IDENTITY` 指定；保持同一个签名身份与 `dev.devdesk.host` 标识，macOS 才能按代码签名要求（Designated Requirement）识别后续构建。
- 开发期建议使用 `scripts/dev/run-host.py` 启动：它会按数据目录在 `~/Library/Application Support/DevDesk/runtime/` 下复用固定的私有运行路径，锁定路径并先验证新副本签名再原子替换，兼容记录了旧应用路径的钥匙串访问控制。
- 直接使用 `cargo build` 编译后，运行前需执行 `scripts/platform/macos/sign-macos.sh target/debug/devdesk-host` 签回原身份，并可通过 `codesign -d -r- target/debug/devdesk-host` 检查指定签名要求。
- **自签证书与正式发行的差异**：本机自签开发证书不含 Apple Team ID，macOS 可能按二进制的 CodeDirectory 哈希限制钥匙串访问，因此重编译后可能需要重新授权；源码开发可使用 `scripts/dev/dev.sh` 配合权限为 `600` 的本地 `.env` 提供开发期 GitHub 与模型凭据。正式发行版使用同一 Team 的 Developer ID Application 签名且不含 `.env`，凭据统一经设置页存入钥匙串。

## 2. 静默读写与显式授权互斥

[credentials_macos.rs](../../../crates/adapters/src/security/credentials_macos.rs) 通过进程内互斥锁严格隔离两类钥匙串访问：

1. **后台静默读写**：关闭系统交互弹窗，确保调度器和普通 RPC 不会卡死在阻塞弹窗上；若条目尚未授权当前签名 Host，立即返回认证错误。
2. **显式交互授权**：独占钥匙串锁并触发 macOS 授权弹窗（建议选择「始终允许」以持久化授权，避免「仅允许一次」导致重复弹窗）。

### 触发显式授权的两种方式

- **Web 设置页**：在服务商设置或 GitHub 连接设置中点击「授权钥匙串」，由运行中的 Host 发起授权并返回授权后的连接检查结果。
- **CLI 命令**（发布包直接运行；源码开发在命令前加 `python3 scripts/dev/run-host.py` 以对齐固定运行路径）：

```bash
./devdesk-host --data "/完整路径/DevDesk 数据" --authorize-credential github
```

命令同样适用于 `integration-secret:<UUID>` 外部集成凭据引用与设置页显示的模型凭据引用：它只读取现有条目以触发系统授权，完成后即可重试原操作。更换数据目录会使用独立的凭据命名空间，需要为该数据集单独配置。

## 3. 验证入口

[credentials_macos.rs](../../../crates/adapters/src/security/credentials_macos.rs) 内联测试覆盖代码签名标识核验、账户命名空间边界以及静默访问与显式授权互斥逻辑；真实钥匙串弹窗授权需使用已签名的 `devdesk-host` 在隔离测试数据集上验证。
