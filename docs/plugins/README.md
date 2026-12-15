# 内置领域插件总览

DevDesk 内核自身保持领域无关，具体业务模型、目录模板、确定性处理器与工作台界面通过独立的**领域包（Domain Package）**交付。L2 领域服务负责业务规则与交付，L3 领域前端负责交互。自带 L3 可随包发布，外部 L3 可独立部署。

当前 `plugins/` 下维护三个独立构建的领域插件。

- **[领域接入包（`domain-onboarding`）](domain-onboarding.md)** 通过 SDK 生成七个岗位和接入工作台，支持业务复盘、建模、委托和试装发布。已有[分项记录](../plans/domain-onboarding/COVERAGE.md)，[P5 整体验收](../plans/domain-onboarding/P5.md)待执行。
- **[软件开发领域（`software-development`）](software-development.md)** 使用 L1 工程扩展 `engineering.git/1`、`engineering.tests/1` 和受控删除 RPC `domain.entity.purge`，支持 Git 仓库、独立 Red/Green 测试、项目回归与 Pull Request 交付。
- **[电商出库领域（`ecommerce-outbound`）](ecommerce-outbound.md)** 的 L2 仅使用 L0 通用能力，覆盖订单审核、库房拣配质检与物流配送签收。

[三包改造计划](../plans/domain-services/PLAN.md)将软件开发和领域接入的自带 L3 定位为生产工作台。独立仓库的打桩日报优先交付 L2，自带 L3 用于内部验证。电商包仍用于现有测试，退役待审查。

---

## 软件开发与电商出库的核心指标对比

| 维度 | `software-development` | `ecommerce-outbound` |
| --- | --- | --- |
| 包版本（`domain.json`） | `0.6.66` | `0.1.21` |
| 出厂目录版本（`bundle_version`） | `software-development-23` | `ecommerce-outbound-3` |
| 平台层级定位 | L2 使用 L1 工程能力，L3 提供研发工作台 | L2 仅使用 L0，L3 提供履约页面 |
| 依赖扩展组（`requires.extensions`） | `engineering.git/1`、`engineering.tests/1` | 无 |
| 隔离页面 RPC 示例（`requires.rpc`） | 项目配置、材料收发、委托接单、流程与角色讨论、Feature 永久清理及归档缓存 | 领域项目与实体、履约流程与角色讨论 |
| 标准（Standard） | `Engineering Standard` (`v20`) | `电商出库履约规范` (`v4`) |
| 工作流（Workflow） | Feature `v20`（4 阶段）、Task `v17`（2 阶段）、Repository Preflight `v1`、Project Test Preflight `v1` 和 6 个改进工作流 | 3 个：下单 `v3`、库房操作 `v4`、物流配送 `v4` |
| 对象类型（Entity Types） | 4 种：`repository:1`、`test-configuration:1`、`feature:1`、`task:1` | 7 种：`order:1`、`sales-order:1`、`shipment:1`、`delivery-receipt:1`、`warehouse:1`、`carrier:1`、`stock-item:1` |
| 角色 / 能力 / Agent | 7 角色、196 条 Capability 修订、173 条 Agent 修订 | 6 角色、6 Capability、6 Agent |
| 技能 / 规范 / 交付类型 | 18 条 Skill 修订、21 条 Spec 修订、37 条 Delivery Type 修订 | 7 Skill、19 Spec、19 Delivery Type |
| 领域工具 / 自定义权限配置 | 1 个领域 Tool、使用内核内置权限配置 | 10 个领域 Tool、3 个自定义 Permission Profile |
| Worker 处理器（`runtime/worker.mjs`） | 6 个（连接、探测、分支、PR、列表、交付验签） | 13 个（10 个领域工具 + 3 个证据验证器） |
| Web UI 贡献（`ui/contributions.json`） | 3 个（`branches` 首页、`delivery`、`engineering-settings`） | 4 个（`fulfillment` 首页、`orders`、`settings`、`workbench`） |
| 呈现目标与样式前缀 | `web.react`（`sdk: 1`, `kit: "0.6"`），`style_prefix: "sd-"` | `web.react`（`sdk: 1`, `kit: "0.6"`），`style_prefix: "eo-"` |

---

## 为新领域选择参考包

- **审批、履约或工单**可参考电商出库。L2 定义对象关系（如 `order → sales-order → shipment → delivery-receipt`）与证据验证器，L0 提供流程编排、持久化、事件流、讨论和人工确认。
- **需要仓库交付的工程流程**可参考软件开发。L2 声明 `engineering.git/1` 与 `engineering.tests/1`，使用 L1 的 Git、Worktree、PR 与测试执行能力，再把自己的分支规则、PR 文案和测试发现逻辑绑定到已有钩子。可在 L2 复用这些能力，工作台交互归 L3。参见[接入新领域时改哪一层](../design/domain-platform.md#接入新领域时改哪一层)。

---

## 独立构建与打包

领域接入包通过 `model.mjs` 生成配置和界面。软件开发与电商出库均自带声明式构建入口 `build.py`，内部调用领域 SDK CLI（`sdk/domain/cli/devdesk-domain.mjs`）与插件独立的 `web/vite.config.ts`，**编译期不依赖 Rust 内核源码**（设置 `DEVDESK_SDK` 指向已发布的 SDK 制品目录即可脱离主仓库构建）。

### 发布脚本一键打包

仓库根目录的 `scripts/release/package.sh` 支持按插件目录名独立打包，并将带版本号的 `.zip` 与 `.sha256` 校验文件输出到 `dist/`（可通过 `DEVDESK_RELEASE_OUT` 指定目录）：

```bash
# 打包软件开发领域插件 -> dist/software-development-0.6.66.zip
./scripts/release/package.sh software-development

# 打包电商出库领域插件 -> dist/ecommerce-outbound-0.1.21.zip
./scripts/release/package.sh ecommerce-outbound
```

### 直接调用 `build.py`（开发与测试）

本地联调或生成浏览器 E2E 测试所需的 `target/web/*.zip` 时，可直接运行插件根目录的 `build.py`：

```bash
# 构建完整 ZIP（自动使用插件自身的 Vite 配置打包 ui/web）
python3 plugins/software-development/build.py target/web/software-development.zip
python3 plugins/ecommerce-outbound/build.py target/web/ecommerce-outbound.zip

# 常用参数
#   --web-dir <dir>    复用已构建好的前端产物目录
#   --rebuild-web      强制重新编译前端产物
#   --runtime-only     跳过 UI（等价于传递 --no-ui），用于构建纯运行时/测试夹具 ZIP
#   --version          打印当前插件版本号
```

生成 ZIP 后，可在运行中的 Web Core「领域管理」页面导入并激活，或通过 CLI / RPC（`domain.install` → `domain.activate`）安装。配置目录、Worker 处理器与 Web 静态资源均随该包摘要（digest）冻结。

---

## 延伸阅读

- [软件开发领域插件详述](software-development.md) — 岗位矩阵、独立 Red/Green 测试、交付证据链与返工机制
- [电商出库领域插件详述](ecommerce-outbound.md) — 零工程扩展的 7 对象模型、3 条业务工作流与 13 个处理器
- [领域平台与扩展分层架构](../design/domain-platform.md) — L0/L1/L2/L3 职责划分与插件运行边界
- [领域 SDK 文档索引](../sdk/README.md) — 编写自定义领域包、`devdesk-domain` CLI、Worker 运行时与前端构建工具链
- [Web 前端架构总览](../web/README.md) — Web Core、`@devdesk/web-sdk` 与 `@devdesk/web-kit` 协作方式
- [新开发者上手指南](../onboard/README.md) — 仓库结构与本地启动路径
