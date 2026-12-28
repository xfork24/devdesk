# 内置领域插件总览

内核不含行业内容。业务模型、配置目录、处理器和工作台界面通过领域包交付：L2 领域服务负责业务规则与交付，L3 前端负责交互。L3 可随包发布，也可独立部署。

[构建清单](../../scripts/release/domains.json)列出三个包。前两个在主仓开发，纳入默认发行及 CI。日报在独立仓库，按需构建。

| 包 | 用途 | 宿主扩展 |
|---|---|---|
| [领域接入（`domain-onboarding`）](domain-onboarding.md) | 业务访谈、建模、委托开发、试装和上线，自带接入工作台 | `engineering.git/1` |
| [软件开发（`software-development`）](software-development.md) | Git 仓库、独立 Red/Green 测试、项目回归与 Pull Request 交付，自带研发工作台 | `engineering.git/1`、`engineering.tests/1` |
| 打桩日报（`pile-driving-report`） | 图片识别、日报生成、复核和审批 | 见其仓库的 `domain.json` |

版本、服务和默认绑定以各包的 `domain.json` 与 `catalog/defaults.json` 为准。

## 运行位置

两个内置包都声明了工程扩展，由[开发 Host](../design/run-binary.md) 执行。集群运行时的包加载器拒绝 `requires.extensions` 非空的包，所以它们不能部署到 Control 与 Runtime。

经它们开发的业务包满足条件后可以部署到集群，条件见[开发标准](../onboard/l0-l1-reuse-standard.md)和[领域服务运行时手册](../runtime/README.md)。

## 为新领域选择参考包

- 通用流程和服务：参考[来件登记夹具](../../tests/fixtures/intake/build.py)。同一模型能生成无界面服务和最小工作台，覆盖实体关系、条件跳过、人工确认、返工和重放。夹具只用于测试。
- 完整工作台：参考[领域接入](domain-onboarding.md)和[软件开发](software-development.md)。其他领域优先交付可独立运行的 L2 服务。
- 需要仓库交付的工程流程：参考软件开发。L2 声明 `engineering.git/1` 与 `engineering.tests/1`，把自己的分支规则、PR 文案和测试发现逻辑绑定到已有钩子。参见[接入新领域时改哪一层](../design/domain-platform.md#接入新领域时改哪一层)。

## 构建与打包

本仓两个包各有 `build.py`，可用 `DEVDESK_SDK` 指定已解压的 SDK。打桩日报不随仓内包交付。显式构建时，用 `DEVDESK_REPORT_SOURCE` 指向[构建清单](../../scripts/release/domains.json)对应的已授权本地仓库，从其 Git HEAD 导出受版本控制文件，在临时目录内运行 `build.sh`，并记录实际提交与内容摘要。构建其他目标不需要日报源码。

### 发布打包

```bash
export DEVDESK_RELEASE_OUT="$(mktemp -d)"
./scripts/release/package.sh software-development domain-onboarding
python3 scripts/release/domains.py verify "$DEVDESK_RELEASE_OUT"
python3 tests/entrypoints/domain_release_set.py "$DEVDESK_RELEASE_OUT"
```

`all` 一并构建 Host、Web Core 和 SDK，并核对本仓两包的版本、源提交、ZIP 内各文件摘要与构建回执。日报用 `./scripts/release/package.sh pile-driving-report` 另行构建，目录中包含外部包时用 `domains.py verify --include-external` 核对。签名、复建比对与部署公钥见[发行完整性](../design/release-integrity.md)。更换发行集合不会删除旧数据集内的包、项目、材料与执行记录。

### 直接调用 `build.py`

本地联调或生成浏览器测试所需的 `target/web/*.zip` 时，直接运行包根目录的 `build.py`：

```bash
# 构建完整 ZIP
python3 plugins/software-development/build.py target/web/software-development.zip
python3 plugins/domain-onboarding/build.py target/web/domain-onboarding.zip

# 软件开发包常用参数
#   --web-dir <dir>    复用已构建好的前端产物目录
#   --rebuild-web      与 --web-dir 同用时，先重新编译前端产物到该目录
#   --runtime-only     跳过 UI（等价于传递 --no-ui），用于构建纯运行时/测试夹具 ZIP
#   --version          打印当前包版本号
```

生成的 ZIP 在 Web Core「领域管理」页面导入并激活，或通过 RPC（`domain.install`、`domain.activate`）安装。配置目录、处理器与 Web 静态资源随包摘要冻结。

## 延伸阅读

- [领域平台与扩展分层](../design/domain-platform.md)
- [领域 SDK 文档索引](../sdk/README.md)
- [Web 前端架构总览](../web/README.md)
- [新开发者上手指南](../onboard/README.md)
