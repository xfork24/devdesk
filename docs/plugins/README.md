# 内置领域插件总览

DevDesk 内核自身保持领域无关，具体业务模型、目录模板、确定性处理器与工作台界面通过独立的**领域包（Domain Package）**交付。L2 领域服务负责业务规则与交付，L3 领域前端负责交互。自带 L3 可随包发布，外部 L3 可独立部署。

[构建清单](../../scripts/release/domains.json)列出三包。软件开发和领域接入在主仓开发，纳入默认发行及 CI。日报从清单 `path` 指定的独立仓库目录按需构建。安装、激活和项目访问授权分别管理。

- **[领域接入包（`domain-onboarding`）](domain-onboarding.md)** 通过 SDK 生成七个岗位和接入工作台，支持业务复盘、建模、委托和试装发布。已有[分项记录](../plans/domain-onboarding/COVERAGE.md)，[P5 整体验收](../plans/domain-onboarding/P5.md)待执行。
- **[软件开发领域（`software-development`）](software-development.md)** 使用 L1 工程扩展 `engineering.git/1`、`engineering.tests/1` 和受控删除 RPC `domain.entity.purge`，支持 Git 仓库、独立 Red/Green 测试、项目回归与 Pull Request 交付。
- **打桩日报（`pile-driving-report`）** 提供图片识别、日报生成、复核和审批。独立网站可作为 L3，自带页面用于内部验证和故障排查。详见[交付语义和验收](../plans/domain-services/ACCEPTANCE.md)。

## 为新领域选择参考包

- **通用流程和服务**可参考[来件登记夹具](../../tests/fixtures/intake/build.py)。同一模型能生成无界面服务和最小工作台，覆盖实体关系、条件跳过、人工确认、返工和重放。夹具只用于测试。
- **完整工作台**可参考[领域接入](domain-onboarding.md)和[软件开发](software-development.md)。这两个领域保留项目设置、分工讨论、执行与交付等面向实际用户的功能。其他领域优先交付可独立运行的 L2 服务。
- **需要仓库交付的工程流程**可参考软件开发。L2 声明 `engineering.git/1` 与 `engineering.tests/1`，使用 L1 的 Git、Worktree、PR 与测试执行能力，再把自己的分支规则、PR 文案和测试发现逻辑绑定到已有钩子。可在 L2 复用这些能力，工作台交互归 L3。参见[接入新领域时改哪一层](../design/domain-platform.md#接入新领域时改哪一层)。

---

## 独立构建与打包

本仓两个包各有 `build.py`，可用 `DEVDESK_SDK` 指定已解压的 SDK。独立日报包从[发行清单](../../scripts/release/domains.json)配置的 `path`（或 `DEVDESK_REPORT_SOURCE`）的 Git HEAD 导出受版本控制文件，在临时目录内运行 `build.sh` 并记录实际提交与内容摘要。

### 发布脚本一键打包

独立日报仓库目录在[发行清单](../../scripts/release/domains.json)的 `path` 字段配置。单独构建平台、软件开发和领域接入无需日报源码。

```bash
export DEVDESK_RELEASE_OUT="$(mktemp -d)"
./scripts/release/package.sh software-development domain-onboarding
python3 scripts/release/domains.py verify "$DEVDESK_RELEASE_OUT"
python3 tests/entrypoints/domain_release_set.py "$DEVDESK_RELEASE_OUT"
```

`all` 会一并构建 Host、Web Core 和 SDK，并核对本仓两包集合、版本、源提交、ZIP 内各文件摘要与构建回执。独立日报用 `./scripts/release/package.sh pile-driving-report` 另行构建，联合核对包含外部包的目录时使用 `domains.py verify --include-external`。正式签名前先核对回执，签名后把来源信息和载荷摘要纳入发行记录。签名、复建比对与部署公钥见[发行完整性](../design/release-integrity.md)。更换发行集合不会删除旧数据集内的包、项目、材料与执行记录，详见[退役记录](../plans/domain-services/RETIREMENT.md)。

### 直接调用 `build.py`（开发与测试）

本地联调或生成浏览器 E2E 测试所需的 `target/web/*.zip` 时，可直接运行插件根目录的 `build.py`：

```bash
# 构建完整 ZIP（自动使用插件自身的 Vite 配置打包 ui/web）
python3 plugins/software-development/build.py target/web/software-development.zip
python3 plugins/domain-onboarding/build.py target/web/domain-onboarding.zip

# 软件开发包常用参数
#   --web-dir <dir>    复用已构建好的前端产物目录
#   --rebuild-web      强制重新编译前端产物
#   --runtime-only     跳过 UI（等价于传递 --no-ui），用于构建纯运行时/测试夹具 ZIP
#   --version          打印当前插件版本号
```

生成 ZIP 后，可在运行中的 Web Core「领域管理」页面导入并激活，或通过 CLI / RPC（`domain.install` → `domain.activate`）安装。配置目录、Worker 处理器与 Web 静态资源均随该包摘要（digest）冻结。

---

## 延伸阅读

- [软件开发领域插件详述](software-development.md) — 岗位矩阵、独立 Red/Green 测试、交付证据链与返工机制
- [领域接入工作台](domain-onboarding.md)
- [领域平台与扩展分层架构](../design/domain-platform.md) — L0/L1/L2/L3 职责划分与插件运行边界
- [领域 SDK 文档索引](../sdk/README.md) — 编写自定义领域包、`devdesk-domain` CLI、Worker 运行时与前端构建工具链
- [Web 前端架构总览](../web/README.md) — Web Core、`@devdesk/web-sdk` 与 `@devdesk/web-kit` 协作方式
- [新开发者上手指南](../onboard/README.md) — 仓库结构与本地启动路径
