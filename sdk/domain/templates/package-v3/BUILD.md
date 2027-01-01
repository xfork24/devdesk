# 构建领域服务包

在源码目录运行以下命令。首次构建需要 Bash、Node.js 24 或更高版本、Python 3.12 或更高版本。

```bash
./build.sh
./build.sh ci
```

第一条命令在仓库根目录的 `dist/` 生成 `<id>-<version>.zip`。第二条命令按 CI 的方式执行检查、测试和打包。正式发布时，Host 另行写入受管来源并签名。

脚本校验 `.devdesk/ci/sdk.tar.gz` 的 SHA-256，在临时目录解压 SDK，退出时清理。若 Python 缺少 `jsonschema` 或 `referencing`，脚本使用 `venv` 和 pip 在临时环境按锁定版本及哈希安装校验依赖。包内测试用到 `materialDesk` 时，脚本同时检查并安装写读 Word、Excel 和图片的依赖，测试直接可用，不必在仓库里另写准备步骤。这一步需要访问 Python 包索引或本地镜像。已有校验依赖时可离线构建。无需安装 npm 包、启动 Host 或检出 DevDesk 源码。

需要指定工具时可设置 `DEVDESK_SDK` 和 `DEVDESK_PYTHON`。显式指定的 SDK 优先，需自行准备匹配的 Python 校验依赖。将工具目录和密钥放在源码目录之外。本地附加构建步骤写入可执行的 `build.local.sh`。

## 服务与平台页面

服务实现在 `services/`，共享库在 `shared/`。在 `domain.json` 的 `businesses[].services` 登记公开服务和版本。平台根据激活目录提供总览、服务入口和交互页面。标准服务包不包含业务页面入口、顶层 `ui` 或页面脚本。SDK 的 `service-page` 只打印平台链接。

升级模板时用新版 SDK 运行 `devdesk-domain template upgrade .`，一并提交脚本、流程、模板记录、SDK 压缩包和校验文件。提交前运行 `./build.sh ci`。
