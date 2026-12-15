# 构建领域包

在包含 `domain.json` 的目录运行 `./build.sh`。脚本调用 DevDesk Domain SDK 校验源码，按 `domain.json` 的 `id` 和 `version` 生成仓库根目录下的 `dist/<id>-<version>.zip`。同版本重复构建会覆盖之前的 ZIP。可在工作台「领域管理」导入该文件。

## L2 领域服务与 L3 领域前端

把业务对象、规则、流程、交付条件及 Worker 放在 L2。工具和处理器按清单声明，通用执行与授权由 L0 负责，按需复用 L1 扩展。业务结果应能在没有打开页面的情况下产生。

L3 负责领域交互和展示。自带页面通过 `ui.targets` 声明，可随同一 ZIP 交付。外部网站也属于 L3，可单独发布。L2 可以没有自带前端。新增页面时，分别验证后台业务和客户端的提交、恢复及结果展示。

## 准备环境

需要 Bash、Node.js 24 及以上、Python 3.12 及以上和与目标 Host 匹配的领域 SDK。打包可以离线进行，无需启动 Host。

如果项目仓库和 `devdesk` 源码仓库在同一父目录，脚本可直接使用后者的 `sdk/domain` 和已配置的 `.venv`。也可以在 PATH 中安装 `devdesk-domain`。

使用独立 SDK 时，解压后把 `DEVDESK_SDK` 设置为包含 `cli/` 和 `catalog.json` 的目录。例如在已解压的 SDK 目录下执行以下命令，首次使用时创建 Python 环境。

```bash
export DEVDESK_SDK="$PWD"
python3 -m venv "$DEVDESK_SDK/.venv"
"$DEVDESK_SDK/.venv/bin/python3" -m pip install 'jsonschema==4.26.0'
```

回到领域包源码目录运行 `./build.sh`。以后只需设置 `DEVDESK_SDK`。如需指定已有的 Python 解释器，设置 `DEVDESK_PYTHON`。请将 SDK、虚拟环境和密钥放在源码目录之外。

脚本打包当前源码和已生成的资源。若项目另有前端编译或测试步骤，先按项目说明执行。正式托管交付仍由 Host 使用 SDK 构建和验签。
