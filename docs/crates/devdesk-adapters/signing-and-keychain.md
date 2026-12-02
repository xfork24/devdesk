# macOS Host 签名与钥匙串

签名标识为 `dev.devdesk.host` 的 Host 直接用 macOS Security Framework 操作钥匙串。发布包只包含这个可执行文件。服务名和账户名沿用此前的格式，数据库中的凭据引用继续指向原有条目。

## 源码构建

首次开发构建可准备并导入本机 DevDesk 签名身份。

```bash
./scripts/platform/macos/setup-macos-signing.sh --prepare
./scripts/platform/macos/setup-macos-signing.sh --import
./scripts/dev/build.sh
```

已有证书可用 `DEVDESK_CODESIGN_IDENTITY` 指定。保持同一个签名身份，macOS 才能按代码签名要求识别后续构建。发布包会核对签名及 Host 标识。开发期间可以用 `scripts/dev/run-host.py` 运行稳定的签名副本。直接运行 `target/release/devdesk-host` 时，重新构建前应结束旧进程。

正常重编译时，保留签名证书、`dev.devdesk.host` 标识和同一数据目录。二进制 SHA 可以变化，macOS 可按相同的签名要求识别新构建。开发启动器也会按数据目录在 `~/Library/Application Support/DevDesk/runtime/` 下复用固定的私有运行路径，以便兼容记录了应用路径的旧访问控制。启动器锁定该运行路径，先验证新副本的签名再原子替换。用 `codesign -d -r- target/debug/devdesk-host` 查看指定签名要求。直接使用 `cargo build` 时，运行前用 `scripts/platform/macos/sign-macos.sh target/debug/devdesk-host` 签回原身份。

本机自签开发证书没有 Apple Team ID。macOS 可按二进制的 CodeDirectory 哈希限制钥匙串条目，即使证书、标识和运行路径保持一致，换成不同构建也可能要求重新授权。源码开发时用 `scripts/dev/dev.sh` 从权限为 `600` 的本地 `.env` 获取 GitHub 和模型凭据。正式发行使用同一 Team 的 Developer ID Application 签名并保留 Host 标识，凭据仍通过发行版设置保存到钥匙串。发行归档不包含 `.env`。

## 为旧凭据授权

升级后如果钥匙串仍信任旧助手，首次访问该条目时需要用户确认新的签名 Host。模型的 API Key 可在服务商设置中点击钥匙串授权。后台读取遇到未授权条目时返回认证错误。

GitHub 连接提示需要钥匙串授权时，可在设置中点击「授权钥匙串」。授权由正在运行的 Host 发起，返回结果包含授权后的连接检查。要持久授权，请在 macOS 弹窗选择「始终允许」。「仅允许一次」等临时授权需要再次确认。首次切换到固定运行路径、使用新证书或签名标识、钥匙串撤销原条目授权，或从旧凭据助手迁移时，可能需要重新授权。钥匙串锁定时先解锁。更换数据目录会使用不同的凭据条目，需要为该数据集配置凭据。

从发布包直接运行的 Host 也可以在终端授权。源码开发使用 Web 设置，或在同样的命令前加上 `python3 scripts/dev/run-host.py`，使授权对应当前数据目录的固定运行副本。

```bash
./devdesk-host --data "/完整路径/DevDesk 数据" --authorize-credential github
```

如需授权其他集成，在同一命令中传入该集成配置保存的 `integration-secret:<UUID>` 引用。命令只读取现有条目以触发系统授权，也适用于设置中显示的模型凭据引用。授权完成后可以重试原来的操作。

## 验证

适配器的 [credentials_macos.rs](../../../crates/adapters/src/credentials_macos.rs) 检查签名和账户命名空间，并测试后台访问与显式授权互斥。实际钥匙串授权需使用签名后的 Host，在测试数据集上进行。
